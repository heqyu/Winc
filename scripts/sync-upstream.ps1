# Winc 上游同步定时任务脚本
# 由 Windows 计划任务每周日凌晨 2:00 调用，也可手动执行：
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\sync-upstream.ps1 [-Push]
# 流程：fetch upstream -> 合并 upstream/dev 进本地 dev（冲突以上游为准，
# 尽量保留本地无冲突改动）-> 生成上游一周改动报告 -> Release 编译验证 -> 记录状态。
# 日志与报告写入 .sync-upstream\（已在 .git\info\exclude 中忽略）。

param(
    # 仓库根目录，默认取脚本所在目录的上一级
    [string]$RepoRoot = (Split-Path -Parent (Split-Path -Parent $PSCommandPath)),
    # 合并成功后是否推送到 origin/dev（默认只做本地合并，不推送）
    [switch]$Push
)

# 用 Continue + $LASTEXITCODE 检查，避免 PS 5.1 下 native stderr 重定向中断脚本
$ErrorActionPreference = "Continue"
$git = "git"

# 计划任务环境 PATH 里可能没有 cargo，补上 rustup 默认安装目录
$cargoBin = Join-Path $env:USERPROFILE ".cargo\bin"
if (Test-Path $cargoBin) { $env:PATH = "$cargoBin;$env:PATH" }

$runId = Get-Date -Format "yyyy-MM-dd_HHmmss"
$metaDir = Join-Path $RepoRoot ".sync-upstream"
$reportDir = Join-Path $metaDir "reports"
New-Item -ItemType Directory -Force -Path $reportDir | Out-Null
$logFile = Join-Path $metaDir "sync-$runId.log"
$stateFile = Join-Path $metaDir "state.json"

function Log($msg) {
    $line = "[{0}] {1}" -f (Get-Date -Format "yyyy-MM-dd HH:mm:ss"), $msg
    Write-Output $line
    Add-Content -Path $logFile -Value $line -Encoding UTF8
}

function Fail($msg) {
    Log "FAIL: $msg"
    exit 1
}

Log "==== Winc 上游同步开始（run $runId）===="

Push-Location $RepoRoot
try {
    # ---------- 1. 前置检查 ----------
    & $git rev-parse --is-inside-work-tree *> $null
    if ($LASTEXITCODE -ne 0) { Fail "$RepoRoot 不是 git 仓库" }

    # 只看已跟踪文件的改动，忽略未跟踪文件（含本脚本与 .sync-upstream）
    $dirty = & $git status --porcelain --untracked-files=no
    if ($dirty) {
        Fail "工作区存在未提交改动，为避免覆盖本地工作本次跳过（请先提交或暂存）"
    }

    $branch = (& $git rev-parse --abbrev-ref HEAD).Trim()
    if ($branch -ne "dev") { Fail "当前分支为 $branch（要求 dev），跳过同步" }

    # 读取上次同步到的上游位置（用于划定本次报告范围）
    $lastUpstream = $null
    if (Test-Path $stateFile) {
        try { $lastUpstream = (Get-Content $stateFile -Raw -Encoding UTF8 | ConvertFrom-Json).last_upstream } catch { $lastUpstream = $null }
    }

    # ---------- 2. 拉取上游 ----------
    Log "git fetch upstream --prune"
    & $git fetch upstream --prune 2>&1 | ForEach-Object { Log "  $_" }
    if ($LASTEXITCODE -ne 0) { Fail "fetch upstream 失败（检查网络后重试）" }

    $upstreamHead = (& $git rev-parse upstream/dev).Trim()
    $mergeBase = (& $git merge-base HEAD upstream/dev).Trim()
    if ($upstreamHead -eq $mergeBase) {
        Log "上游无新提交（upstream/dev = $upstreamHead），结束"
        @{ last_upstream = $upstreamHead; last_run = (Get-Date -Format "yyyy-MM-dd HH:mm:ss"); result = "no-change" } |
            ConvertTo-Json | Set-Content -Path $stateFile -Encoding UTF8
        Log "==== 同步结束（无变化）===="
        exit 0
    }
    $behind = [int](& $git rev-list --count HEAD..upstream/dev)
    $ahead = [int](& $git rev-list --count upstream/dev..HEAD)
    Log "开始合并：上游领先 $behind 个提交，本地独有 $ahead 个提交"

    # ---------- 3. 合并（冲突以上游为准，保留本地无冲突改动） ----------
    & $git merge upstream/dev -X theirs --no-edit -m "Merge upstream/dev into dev：以上游为准合并，保留本地无冲突改动" 2>&1 |
        ForEach-Object { Log "  $_" }
    if ($LASTEXITCODE -ne 0) {
        # delete/modify、rename 等非内容冲突 -X theirs 不会自动裁决：逐个按"以上游为准"处理
        $leftover = @(& $git diff --name-only --diff-filter=U)
        foreach ($p in $leftover) {
            Log "遗留冲突按上游裁决: $p"
            & $git cat-file -e "upstream/dev:$($p)" 2>$null
            if ($LASTEXITCODE -eq 0) {
                # 上游仍保留该文件 → 取上游版本
                & $git checkout upstream/dev -- $p 2>&1 | ForEach-Object { Log "  $_" }
                & $git add -- $p
            }
            else {
                # 上游已删除该文件 → 跟随删除
                & $git rm -f -- $p 2>&1 | ForEach-Object { Log "  $_" }
            }
        }
        if (@(& $git diff --name-only --diff-filter=U).Count -gt 0) {
            Fail "仍有无法自动裁决的冲突，请人工处理后重跑"
        }
        & $git commit --no-edit 2>&1 | ForEach-Object { Log "  $_" }
        if ($LASTEXITCODE -ne 0) { Fail "合并提交失败" }
    }
    $mergeCommit = (& $git rev-parse --short HEAD).Trim()
    Log "合并完成：merge commit $mergeCommit"

    # ---------- 4. 生成上游改动报告 ----------
    # 划定统计范围：优先用上次同步的上游位置，状态缺失/失效时回退为最近 7 天
    $lastUpstreamValid = $false
    if ($lastUpstream) {
        & $git cat-file -e "$lastUpstream" 2>$null
        if ($LASTEXITCODE -eq 0) { $lastUpstreamValid = $true }
    }
    if ($lastUpstreamValid) { $range = "$lastUpstream..upstream/dev" } else { $range = "UPSTREAM_DEV_LAST_7_DAYS" }
    $reportFile = Join-Path $reportDir "$($runId.Split('_')[0])-upstream-weekly.md"

    "# Winc 上游改动报告" | Out-File -FilePath $reportFile -Encoding UTF8
    "- 生成时间：$(Get-Date -Format 'yyyy-MM-dd HH:mm:ss')" | Out-File -FilePath $reportFile -Append -Encoding UTF8
    if ($range -eq "UPSTREAM_DEV_LAST_7_DAYS") {
        "- 统计范围：upstream/dev 最近 7 天" | Out-File -FilePath $reportFile -Append -Encoding UTF8
        $logRange = @("--since=7.days.ago", "upstream/dev")
    }
    else {
        "- 统计范围：$range（上次同步之后）" | Out-File -FilePath $reportFile -Append -Encoding UTF8
        $logRange = @($range)
    }

    $commitCount = [int](& $git rev-list --count @logRange)
    "- 提交数：$commitCount" | Out-File -FilePath $reportFile -Append -Encoding UTF8
    # 代码量统计：范围起点取"上次同步位置"或"7 天前的最新提交"
    if ($lastUpstreamValid) { $diffFrom = $lastUpstream } else { $diffFrom = (& $git rev-list -1 --before="7.days.ago" upstream/dev).Trim() }
    $shortstat = (& $git diff --shortstat $diffFrom upstream/dev 2>$null)
    if ($shortstat) { "- 代码量：$($shortstat.Trim())" | Out-File -FilePath $reportFile -Append -Encoding UTF8 }
    "" | Out-File -FilePath $reportFile -Append -Encoding UTF8

    # 按提交类型分组列出非 merge 提交标题
    "## 功能与修复明细（按类型）" | Out-File -FilePath $reportFile -Append -Encoding UTF8
    $subjects = @(& $git log --no-merges --pretty="format:%s" @logRange)
    $groups = [ordered]@{
        feat = "新功能"; fix = "问题修复"; perf = "性能优化"; refactor = "重构"
        docs = "文档"; test = "测试"; ci = "构建/CI"; other = "其他"
    }
    foreach ($key in $groups.Keys) {
        $matched = @($subjects | Where-Object { $_ -match "^$key(\(|:)" -or ($key -eq "other" -and $_ -notmatch "^(feat|fix|perf|refactor|docs|test|ci)(\(|:)") })
        if ($matched.Count -gt 0) {
            "" | Out-File -FilePath $reportFile -Append -Encoding UTF8
            "### $($groups[$key])（$($matched.Count)）" | Out-File -FilePath $reportFile -Append -Encoding UTF8
            foreach ($s in $matched) { "- $s" | Out-File -FilePath $reportFile -Append -Encoding UTF8 }
        }
    }

    # 合入的 PR 列表
    $prs = @(& $git log --merges --pretty="format:%s" @logRange | Where-Object { $_ -match "Merge pull request #(\d+)" })
    if ($prs.Count -gt 0) {
        "" | Out-File -FilePath $reportFile -Append -Encoding UTF8
        "## 合入的 PR（$($prs.Count)）" | Out-File -FilePath $reportFile -Append -Encoding UTF8
        foreach ($s in $prs) { "- $s" | Out-File -FilePath $reportFile -Append -Encoding UTF8 }
    }

    # 合并后本地仍保留的自有改动规模
    $oursStat = (& $git diff --shortstat upstream/dev HEAD)
    "" | Out-File -FilePath $reportFile -Append -Encoding UTF8
    "## 本地保留的自有改动" | Out-File -FilePath $reportFile -Append -Encoding UTF8
    "- 相对 upstream/dev 的差异：$oursStat" | Out-File -FilePath $reportFile -Append -Encoding UTF8
    Log "报告已生成：$reportFile"

    # ---------- 5. Release 编译验证 ----------
    Log "cargo build --release 开始（可能耗时较长）"
    & cargo build --release 2>&1 | ForEach-Object { Log "  $_" }
    if ($LASTEXITCODE -ne 0) {
        Fail "Release 编译失败——合并提交 $mergeCommit 已生成，请人工修复；状态文件未更新，下次运行将重复覆盖该范围的报告"
    }
    Log "Release 编译通过"

    # ---------- 6. 更新状态（编译通过才推进报告基准） ----------
    @{ last_upstream = $upstreamHead; last_run = (Get-Date -Format "yyyy-MM-dd HH:mm:ss"); result = "ok"; merge_commit = $mergeCommit } |
        ConvertTo-Json | Set-Content -Path $stateFile -Encoding UTF8

    if ($Push) {
        Log "git push origin dev"
        & $git push origin dev 2>&1 | ForEach-Object { Log "  $_" }
        if ($LASTEXITCODE -ne 0) { Fail "推送到 origin 失败（合并与编译已成功，仅推送未完成）" }
    }

    Log "==== 同步成功 ===="
    exit 0
}
finally {
    Pop-Location
}
