//! 两张函数表。引用仅在同步调用中有效，所有跨库的内存由创建方释放。
use crate::{R, market::*, rows::*, strategy::*, trade::*};
use std::{ffi::c_void, mem::MaybeUninit};

/// 传入的句柄和订单归属由宿主决定，策略无法指定其他策略名称。
#[repr(C)]
pub struct HostApi {
    pub submit: unsafe extern "C" fn(*const c_void, &OrderRequest) -> u64,
    pub buy_by_weight: unsafe extern "C" fn(*const c_void, i64, f64, u32) -> u64,
    pub cancel: unsafe extern "C" fn(*const c_void, u64) -> bool,
    pub order: unsafe extern "C" fn(*const c_void, u64, *mut OrderUpdate) -> bool,
    pub position: unsafe extern "C" fn(*const c_void, *mut Position) -> bool,
    pub account: unsafe extern "C" fn(*const c_void, *mut Account) -> bool,
    pub save: unsafe extern "C" fn(*const c_void, BytesRef<'_>) -> bool,
}

/// 同一交易日内按股票独立编号。多股票并发时不能用序号比较全市场先后。
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Event {
    pub date: u32,
    /// HHMMSSmmm。收盘回调使用最后处理时间，至少为 15:00。
    pub time: u32,
    /// 全局生命周期没有股票，数字部分为 0。
    pub symbol: Symbol,
    /// 当日单股本地事件号，同一笔行情与对应交易回报共用序号。
    pub seq: u64,
}

/// 宿主在回调栈上临时提供的数据和功能入口，不可保存到其他线程或下一次回调。
#[repr(C)]
pub struct Context<'a> {
    pub event: Event,
    /// 只有原始行情和市场撤单回调携带 CSV 字节，盘口、生命周期与交易回报收到空切片。
    pub raw: BytesRef<'a>,
    host: &'a HostApi,
    handle: *const c_void,
    state: BytesRef<'a>,
}

impl<'a> Context<'a> {
    /// # Safety
    /// handle 及函数表须在整个借用期有效。返回 true 的查询必须已初始化输出。
    /// 所有函数必须同步消费借用，不能跨回调保留句柄。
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
            raw: BytesRef::new(raw),
            state: BytesRef::new(state),
        }
    }
    /// 仅在 on_mount 期间读取。策略自行决定内容、格式和恢复办法。
    pub fn mounted_data(&self) -> &[u8] {
        self.state.as_bytes()
    }
    /// 仅在 on_reload_before 期间可写。后一次写入替换前一次。
    pub fn save_state(&self, bytes: &[u8]) -> R {
        unsafe { (self.host.save)(self.handle, BytesRef::new(bytes)) }
            .then_some(())
            .ok_or_else(|| "保存挂载数据失败".into())
    }
    // 让宿主填充调用方的输出空间，失败时不读取未初始化内存。
    fn read<T>(&self, call: impl FnOnce(*mut T) -> bool) -> Option<T> {
        let mut out = MaybeUninit::uninit();
        // SAFETY: 只有宿主已写入完整对象时才读取，遵守 new 的契约。
        call(out.as_mut_ptr()).then(|| unsafe { out.assume_init() })
    }
    /// 按当前交易通道提交委托，返回宿主订单号。
    pub fn submit_order(&self, request: &OrderRequest) -> R<u64> {
        let id = unsafe { (self.host.submit)(self.handle, request) };
        if id == 0 {
            Err("报单未受理".into())
        } else {
            Ok(id)
        }
    }
    // 从当前事件取股票代码并构造限价请求。
    fn submit(&self, side: Side, price: i64, qty: i64) -> R<u64> {
        self.submit_order(&OrderRequest {
            symbol: self.event.symbol,
            side,
            price,
            qty,
            client_tag: 0,
        })
    }
    /// 按万分之一元的限价买入当前股票，数量单位为股。
    pub fn buy(&self, price: i64, qty: i64) -> R<u64> {
        self.submit(Side::Buy, price, qty)
    }
    /// 按日初净值的目标比例买入。价格单位万分之一元，weight 取 (0, 1]，例如 0.1 代表 10%。
    /// 先向下取整到 100 股，日初预算或可用余额不足则整单拒绝。当日已受理买入笔数上限为 0 时不限。
    pub fn buy_by_weight(&self, price: i64, weight: f64, max_daily_buys: u32) -> R<u64> {
        // SAFETY: 宿主同步使用当前股票的会话，返回 0 表示请求未受理。
        let id = unsafe { (self.host.buy_by_weight)(self.handle, price, weight, max_daily_buys) };
        if id == 0 {
            Err("按权重买入未受理".into())
        } else {
            Ok(id)
        }
    }

    /// 按万分之一元的限价卖出当前股票，数量单位为股。
    pub fn sell(&self, price: i64, qty: i64) -> R<u64> {
        self.submit(Side::Sell, price, qty)
    }
    /// 请求撤销宿主订单号对应的未成交余量。
    pub fn cancel_order(&self, id: u64) -> R {
        unsafe { (self.host.cancel)(self.handle, id) }
            .then_some(())
            .ok_or_else(|| "未能撤单".into())
    }
    /// 按宿主订单号查询本会话中最近的委托状态。
    pub fn get_order(&self, id: u64) -> Option<OrderUpdate> {
        self.read(|out| unsafe { (self.host.order)(self.handle, id, out) })
    }
    /// 查询当前股票持仓，非交易回调可能没有会话。
    pub fn get_position(&self) -> Option<Position> {
        self.read(|out| unsafe { (self.host.position)(self.handle, out) })
    }
    /// 查询策略资金信息，非交易回调可能没有会话。
    pub fn get_account(&self) -> Option<Account> {
        self.read(|out| unsafe { (self.host.account)(self.handle, out) })
    }
}

/// 生命周期由普通枚举区分，宿主和策略共用这一套顺序。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Lifecycle {
    /// 首次加载以及每次加载候选库时准备资源。
    Load,
    /// 读取旧库传入的状态。首次挂载没有数据，返回错误会拒绝本次更新。
    Mount,
    /// 初次挂载成功后执行一次初始化，热更新不重复执行。
    Init,
    /// 交易日开始，当前日期见 ctx.event.date。
    DayStart,
    /// 本证券首条行情前初始化个股状态，其他股票可能同时进入。
    SymbolStart,
    /// 个股结算和撤余结束，可汇总当前证券对应的策略统计。
    SymbolEnd,
    /// 当天所有证券都处理完毕，可以汇总当日数据。
    DayEnd,
    /// 更新前用 ctx.save_state 保存数据，旧实例应保留回退所需状态。
    ReloadBefore,
    /// 新实例挂载成功后恢复工作，失败则沿用旧库。
    ReloadAfter,
    /// 卸载前停止策略启动的任务并等待其退出。
    Unload,
}

/// 逐笔参数借用宿主解码好的数值行和可选的当前十档。Context 独立提供事件信息及交易能力。
#[repr(C)]
pub struct MarketCallbacks {
    pub on_order:
        unsafe extern "C" fn(Instance, &Context, &OrderRow, Option<&OrderBookView>) -> i32,
    pub on_trade:
        unsafe extern "C" fn(Instance, &Context, &TradeRow, Option<&OrderBookView>) -> i32,
    pub on_cancel:
        unsafe extern "C" fn(Instance, &Context, &CancelRow, Option<&OrderBookView>) -> i32,
    pub on_quote: unsafe extern "C" fn(Instance, &Context, &QuoteRow) -> i32,
    /// 只读盘口由宿主持有，在本次同步回调结束前有效。
    pub on_orderbook: unsafe extern "C" fn(Instance, &Context, &OrderBookView) -> i32,
}

/// 交易回报单独成组，避免把策略本身的委托和市场逐笔混用。
#[repr(C)]
pub struct TradeCallbacks {
    pub on_order_update: unsafe extern "C" fn(Instance, &Context, &OrderUpdate) -> i32,
    pub on_execution: unsafe extern "C" fn(Instance, &Context, &Execution) -> i32,
    pub on_cancel_update: unsafe extern "C" fn(Instance, &Context, &CancelUpdate) -> i32,
    pub on_position: unsafe extern "C" fn(Instance, &Context, &Position) -> i32,
    pub on_account: unsafe extern "C" fn(Instance, &Context, &Account) -> i32,
    pub on_trade_error: unsafe extern "C" fn(Instance, &Context, &TradeError) -> i32,
}

/// 只由对应 DLL 的适配函数还原，宿主不得解引用或自行释放。
#[repr(transparent)]
#[derive(Clone, Copy)]
pub struct Instance(*const c_void);

// SAFETY: 只能从静态、可共享的策略创建句柄。访问必须使用同一动态库的函数表且库仍存活。
unsafe impl Sync for Instance {}
unsafe impl Send for Instance {}

/// 所有回调均有实现。函数表只在加载时按值交接，逐笔调用共享不可变引用。
#[repr(C)]
pub struct PluginApi {
    pub instance: Instance,
    /// 创建函数表时从同一个策略实例取得，宿主在库卸载前复制名称。
    name: BytesRef<'static>,
    /// 随同名称读取的模拟开户本金，单位为元。
    initial_cash: i64,
    pub lifecycle: unsafe extern "C" fn(Instance, &Context, Lifecycle) -> i32,
    pub market: MarketCallbacks,
    pub trade: TradeCallbacks,
}

impl PluginApi {
    /// 函数与实例在同一个泛型构造器里绑定，调用方无须编写注册宏或传递 Rust 虚表。
    pub fn new<S: Strategy>(strategy: &'static S) -> Self {
        // 名称与本金来自同一实例。捕获策略异常，空名称或无效本金由宿主拒绝。
        let (name, initial_cash) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            (strategy.get_strategy_name(), strategy.initial_cash())
        }))
        .unwrap_or_default();
        Self {
            name: BytesRef::new(name.as_bytes()),
            initial_cash,
            instance: Instance(std::ptr::from_ref(strategy).cast()),
            lifecycle: lifecycle::<S>,
            market: MarketCallbacks {
                on_order: on_order::<S>,
                on_trade: on_trade::<S>,
                on_cancel: on_cancel::<S>,
                on_quote: on_quote::<S>,
                on_orderbook: on_orderbook::<S>,
            },
            trade: TradeCallbacks {
                on_order_update: on_order_update::<S>,
                on_execution: on_execution::<S>,
                on_cancel_update: on_cancel_update::<S>,
                on_position: on_position::<S>,
                on_account: on_account::<S>,
                on_trade_error: on_trade_error::<S>,
            },
        }
    }

    /// 首次模拟开户使用的本金，尚未换算为交易通道的内部金额单位。
    pub fn initial_cash(&self) -> i64 {
        self.initial_cash
    }

    /// 返回与回调绑定的策略名称，借用不跨越当前库的生命周期。
    pub fn get_strategy_name(&self) -> &str {
        std::str::from_utf8(self.name.as_bytes()).unwrap_or_default()
    }
}

/// 宿主先读公共库版本，确认一致后才按该版本的布局调用 strategy_plugin。
pub type TextFn = unsafe extern "C" fn() -> BytesRef<'static>;
pub type EntryFn = unsafe extern "C" fn() -> PluginApi;

/// 所有策略自动导出公共库版本，不能被策略自己的包版本覆盖。
#[unsafe(export_name = "get_api_version")]
pub extern "C" fn api_version() -> BytesRef<'static> {
    BytesRef::new(crate::get_api_version().as_bytes())
}

/// 只在动态库内恢复具体类型，返回值和 panic 都在本侧转换为状态码。
/// # Safety
/// 句柄和回调必须来自同一次 PluginApi::new，且该动态库还在运行。
#[inline]
unsafe fn invoke<S: Strategy>(instance: Instance, f: impl FnOnce(&S) -> R) -> i32 {
    // SAFETY: 宿主把同一份函数表的静态共享实例原样传回。
    let strategy = unsafe { &*instance.0.cast::<S>() };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if let Err(e) = f(strategy) {
            eprintln!("策略回调出错 {e}");
            -1
        } else {
            0
        }
    }))
    .unwrap_or(-2)
}

/// 生命周期只在个股起止、交易日边界和动态库交接时分派。
unsafe extern "C" fn lifecycle<S: Strategy>(
    instance: Instance,
    ctx: &Context,
    stage: Lifecycle,
) -> i32 {
    unsafe {
        invoke::<S>(instance, |s| match stage {
            Lifecycle::Load => s.on_load(ctx),
            Lifecycle::Mount => s.on_mount(ctx),
            Lifecycle::Init => s.on_init(ctx),
            Lifecycle::DayStart => s.on_day_start(ctx),
            Lifecycle::SymbolStart => s.on_symbol_start(ctx),
            Lifecycle::SymbolEnd => s.on_symbol_end(ctx),
            Lifecycle::DayEnd => s.on_day_end(ctx),
            Lifecycle::ReloadBefore => s.on_reload_before(ctx),
            Lifecycle::ReloadAfter => s.on_reload_after(ctx),
            Lifecycle::Unload => s.on_unload(ctx),
        })
    }
}

/// 以两个借用关联委托和十档，直接复用宿主的行数据。
unsafe extern "C" fn on_order<S: Strategy>(
    instance: Instance,
    ctx: &Context,
    row: &OrderRow,
    book: Option<&OrderBookView>,
) -> i32 {
    let event = Order::new(row, book);
    unsafe { invoke::<S>(instance, |s| s.on_order(ctx, &event)) }
}

/// 以两个借用关联成交和十档，直接复用宿主的行数据。
unsafe extern "C" fn on_trade<S: Strategy>(
    instance: Instance,
    ctx: &Context,
    row: &TradeRow,
    book: Option<&OrderBookView>,
) -> i32 {
    let event = Trade::new(row, book);
    unsafe { invoke::<S>(instance, |s| s.on_trade(ctx, &event)) }
}

/// 以两个借用关联撤单和十档，直接复用宿主的行数据。
unsafe extern "C" fn on_cancel<S: Strategy>(
    instance: Instance,
    ctx: &Context,
    row: &CancelRow,
    book: Option<&OrderBookView>,
) -> i32 {
    let event = Cancel::new(row, book);
    unsafe { invoke::<S>(instance, |s| s.on_cancel(ctx, &event)) }
}

/// 快照直接传引用，所有策略共享宿主已解析的十档。
unsafe extern "C" fn on_quote<S: Strategy>(
    instance: Instance,
    ctx: &Context,
    row: &QuoteRow,
) -> i32 {
    unsafe { invoke::<S>(instance, |s| s.on_quote(ctx, row)) }
}

/// 独立盘口和逐笔查询都借用同一份十档，策略无法修改宿主的盘口。
unsafe extern "C" fn on_orderbook<S: Strategy>(
    instance: Instance,
    ctx: &Context,
    book: &OrderBookView,
) -> i32 {
    unsafe { invoke::<S>(instance, |s| s.on_orderbook(ctx, book)) }
}

/// 本策略的委托状态变更，含累计成交量。
unsafe extern "C" fn on_order_update<S: Strategy>(
    instance: Instance,
    ctx: &Context,
    row: &OrderUpdate,
) -> i32 {
    unsafe { invoke::<S>(instance, |s| s.on_order_update(ctx, row)) }
}

/// 本策略单次成交，和市场逐笔成交分开处理。
unsafe extern "C" fn on_execution<S: Strategy>(
    instance: Instance,
    ctx: &Context,
    row: &Execution,
) -> i32 {
    unsafe { invoke::<S>(instance, |s| s.on_execution(ctx, row)) }
}

/// 本策略成功撤销的剩余数量。
unsafe extern "C" fn on_cancel_update<S: Strategy>(
    instance: Instance,
    ctx: &Context,
    row: &CancelUpdate,
) -> i32 {
    unsafe { invoke::<S>(instance, |s| s.on_cancel_update(ctx, row)) }
}

/// 当前证券的总持仓与可卖股数。
unsafe extern "C" fn on_position<S: Strategy>(
    instance: Instance,
    ctx: &Context,
    row: &Position,
) -> i32 {
    unsafe { invoke::<S>(instance, |s| s.on_position(ctx, row)) }
}

/// 本策略的资金变化，单位为万分之一元。
unsafe extern "C" fn on_account<S: Strategy>(
    instance: Instance,
    ctx: &Context,
    row: &Account,
) -> i32 {
    unsafe { invoke::<S>(instance, |s| s.on_account(ctx, row)) }
}

/// 交易通道拒绝请求时附带宿主订单号与错误码。
unsafe extern "C" fn on_trade_error<S: Strategy>(
    instance: Instance,
    ctx: &Context,
    row: &TradeError,
) -> i32 {
    unsafe { invoke::<S>(instance, |s| s.on_trade_error(ctx, row)) }
}
