//! 两张函数表。引用仅在同步调用中有效，所有跨库的内存由创建方释放。
use crate::{R, market::*, trade::*, 行数据::*};
use std::{ffi::c_void, mem::MaybeUninit};

/// 传入的句柄和订单归属由宿主决定，策略无法指定其他策略名称。
#[repr(C)]
pub struct HostApi {
    pub orderbook: unsafe extern "C" fn(*const c_void, *mut 实时盘口) -> bool,
    pub submit: unsafe extern "C" fn(*const c_void, &委托请求) -> u64,
    pub cancel: unsafe extern "C" fn(*const c_void, u64) -> bool,
    pub order: unsafe extern "C" fn(*const c_void, u64, *mut 委托回报) -> bool,
    pub position: unsafe extern "C" fn(*const c_void, *mut 持仓) -> bool,
    pub account: unsafe extern "C" fn(*const c_void, *mut 账户资金) -> bool,
    pub save: unsafe extern "C" fn(*const c_void, 字节引用<'_>) -> bool,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Event {
    pub 日期: u32,
    /// HHMMSSmmm。收盘回调使用最后处理时间，至少为 15:00。
    pub 时间: u32,
    /// 全局生命周期没有股票，数字部分为 0。
    pub 股票代码: 股票代码,
    /// 当日单股本地事件号，同一原始消息与盘口共用一个序号。
    pub 序号: u64,
}

#[repr(C)]
pub struct Context<'a> {
    pub event: Event,
    pub 原行: 字节引用<'a>,
    host: &'a HostApi,
    handle: *const c_void,
    state: 字节引用<'a>,
}

impl<'a> Context<'a> {
    /// # Safety
    /// handle 及函数表须在整个借用期有效。返回 true 的查询必须已初始化输出。
    /// 所有函数必须同步消费借用数据，不得把异常抛过边界。
    pub unsafe fn new(
        host: &'a HostApi,
        handle: *const c_void,
        event: Event,
        raw: &'a [u8],
        state: &'a [u8],
    ) -> Self {
        Self {
            host,
            handle,
            event,
            原行: 字节引用::new(raw),
            state: 字节引用::new(state),
        }
    }
    /// 仅在 on_mount 期间读取。策略自行决定内容、格式和恢复办法。
    pub fn mounted_data(&self) -> &[u8] {
        self.state.as_bytes()
    }
    /// 仅在 on_reload_before 期间可写。后一次写入替换前一次。
    pub fn save_state(&self, bytes: &[u8]) -> R {
        unsafe { (self.host.save)(self.handle, 字节引用::new(bytes)) }
            .then_some(())
            .ok_or_else(|| "保存挂载数据失败".into())
    }
    fn read<T>(&self, call: impl FnOnce(*mut T) -> bool) -> Option<T> {
        let mut out = MaybeUninit::uninit();
        // SAFETY: 只有宿主已写入完整对象时才读取，遵守 new 的契约。
        call(out.as_mut_ptr()).then(|| unsafe { out.assume_init() })
    }
    pub fn orderbook(&self) -> Option<实时盘口> {
        self.read(|out| unsafe { (self.host.orderbook)(self.handle, out) })
    }
    pub fn submit_order(&self, request: &委托请求) -> R<u64> {
        let id = unsafe { (self.host.submit)(self.handle, request) };
        if id == 0 {
            Err("报单未受理".into())
        } else {
            Ok(id)
        }
    }
    fn submit(&self, 方向: 买卖, 价格: i64, 数量: i64) -> R<u64> {
        self.submit_order(&委托请求 {
            股票代码: self.event.股票代码,
            方向,
            价格,
            数量,
            自定义编号: 0,
        })
    }
    pub fn buy(&self, price: i64, qty: i64) -> R<u64> {
        self.submit(买卖::买入, price, qty)
    }
    pub fn sell(&self, price: i64, qty: i64) -> R<u64> {
        self.submit(买卖::卖出, price, qty)
    }
    pub fn cancel_order(&self, id: u64) -> R {
        unsafe { (self.host.cancel)(self.handle, id) }
            .then_some(())
            .ok_or_else(|| "未能撤单".into())
    }
    pub fn get_order(&self, id: u64) -> Option<委托回报> {
        self.read(|out| unsafe { (self.host.order)(self.handle, id, out) })
    }
    pub fn get_position(&self) -> Option<持仓> {
        self.read(|out| unsafe { (self.host.position)(self.handle, out) })
    }
    pub fn get_account(&self) -> Option<账户资金> {
        self.read(|out| unsafe { (self.host.account)(self.handle, out) })
    }
}

// 每个函数均可缺省，宿主只读取已注册的槽位。Rust Result 只在本库内部使用。
#[allow(non_camel_case_types)]
#[doc(hidden)]
pub mod args {
    use super::*;
    pub type on_order<'a> = 逐笔委托<'a>;
    pub type on_trade<'a> = 逐笔成交<'a>;
    pub type on_cancel<'a> = 逐笔撤单<'a>;
    pub type on_quote<'a> = 行情快照<'a>;
    pub type on_orderbook<'a> = 实时盘口;
    pub type on_order_update<'a> = 委托回报;
    pub type on_execution<'a> = 成交回报;
    pub type on_cancel_update<'a> = 撤单回报;
    pub type on_position<'a> = 持仓;
    pub type on_account<'a> = 账户资金;
    pub type on_trade_error<'a> = 交易错误;
}

macro_rules! callbacks {
    ($group:ident, $($field:ident),+) => {
        #[repr(C)]
        #[derive(Default)]
        pub struct $group {
            $(pub $field: Option<for<'a> unsafe extern "C" fn(&'a Context<'a>, &'a args::$field<'a>)->i32>,)+
        }
    };
}

callbacks!(
    MarketCallbacks,
    on_order,
    on_trade,
    on_cancel,
    on_quote,
    on_orderbook
);
callbacks!(
    TradeCallbacks,
    on_order_update,
    on_execution,
    on_cancel_update,
    on_position,
    on_account,
    on_trade_error
);

pub type Hook = unsafe extern "C" fn(&Context<'_>) -> i32;
#[repr(C)]
#[derive(Default)]
pub struct Lifecycle {
    pub on_load: Option<Hook>,
    pub on_mount: Option<Hook>,
    pub on_init: Option<Hook>,
    pub on_day_start: Option<Hook>,
    pub on_symbol_start: Option<Hook>,
    pub on_symbol_end: Option<Hook>,
    pub on_day_end: Option<Hook>,
    pub on_reload_before: Option<Hook>,
    pub on_reload_after: Option<Hook>,
    pub on_unload: Option<Hook>,
}

#[repr(C)]
#[derive(Default)]
pub struct PluginApi {
    pub market: MarketCallbacks,
    pub trade: TradeCallbacks,
    pub lifecycle: Lifecycle,
}

/// 版本、名称在读取函数表之前获取，返回值只能在 DLL 存活时访问。
pub type TextFn = unsafe extern "C" fn() -> 字节引用<'static>;
pub type EntryFn = unsafe extern "C" fn() -> *const PluginApi;

/// 将 DLL 的错误和可展开的 panic 截在本侧。宿主函数表也要在本侧捕获 panic。
#[doc(hidden)]
pub fn invoke(f: impl FnOnce() -> R) -> i32 {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if let Err(e) = f() {
            eprintln!("策略回调出错 {e}");
            -1
        } else {
            0
        }
    }))
    .unwrap_or(-2)
}
