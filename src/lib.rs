//! tick-backtest 和策略 DLL 共用的接口。按回调借用行情，转换错误只在本模块所在的进程映像内处理。
#[path = "rows.rs"]
pub mod rows;
pub type R<T = ()> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// 编译此公共库时的 Cargo 包版本。宿主和动态库都用同一个版本来源。
pub const fn get_api_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

pub mod abi;
pub mod market;
pub mod strategy;
pub mod trade;
pub mod prelude {
    pub use crate::{
        R,
        abi::{Context, PluginApi, strategy_name},
        market::*,
        rows::*,
        strategy::*,
        trade::*,
    };
}
