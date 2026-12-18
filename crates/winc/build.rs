//! 构建脚本：把应用图标嵌入 Windows 的 `winc.exe`，文件管理器、文件关联和任务栏都从这里取图标。

#[path = "build_icon.rs"]
mod build_icon;

use std::env::var;
use std::path::Path;
use std::process::Command;

/// 图标组的资源编号，运行时按此编号加载窗口图标（见 `App::resumed`）。
const ICON_GROUP: u16 = 1;
/// 应用图标的路径，相对于本 crate 的目录。
const ICO: &str = "../winc-app/assets/winc.ico";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=build_icon.rs");
    println!("cargo:rerun-if-changed={ICO}");

    if !var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows") {
        return;
    }
    let env = var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if env != "msvc" && env != "gnu" {
        return;
    }

    let ico = std::fs::read(ICO).expect("读取应用图标");
    let res = build_icon::icon_resources(&ico, ICON_GROUP).expect("解析应用图标");
    let out_dir = var("OUT_DIR").expect("Cargo 总是设置 OUT_DIR");
    let res_path = Path::new(&out_dir).join("winc.res");
    std::fs::write(&res_path, res).expect("写入资源文件");

    if env == "msvc" {
        println!("cargo:rustc-link-arg-bin=winc={}", res_path.display());
    } else {
        let obj_path = Path::new(&out_dir).join("winc.o");
        compile_gnu_resource(&res_path, &obj_path);
        println!("cargo:rustc-link-arg-bin=winc={}", obj_path.display());
    }
}

/// GNU 链接器不直接接受 `.res` 文件，用 `windres` 转成 COFF 目标文件再参与链接。
fn compile_gnu_resource(res_path: &Path, obj_path: &Path) {
    let arch = var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let prefixed = (!arch.is_empty()).then(|| format!("{arch}-w64-mingw32-windres"));
    let candidates = ["windres"]
        .into_iter()
        .chain(prefixed.as_deref());

    for tool in candidates {
        match Command::new(tool)
            .args(["-J", "res", "-i"])
            .arg(res_path)
            .args(["-O", "coff", "-o"])
            .arg(obj_path)
            .status()
        {
            Ok(status) if status.success() => return,
            Ok(status) => panic!("{tool} 转换图标资源失败，退出码：{status}"),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => panic!("无法执行 {tool}：{err}"),
        }
    }
    panic!("未找到 windres，无法在 Windows GNU 目标下嵌入应用图标");
}
