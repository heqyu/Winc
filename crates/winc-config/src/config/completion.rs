//! 按解析表和光标所在的对象生成补全。

/// 配置文档的种类。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ConfigFile {
    /// 用户配置。
    User,
    /// 项目配置。
    Project,
    /// 运行配置。
    Run,
}
