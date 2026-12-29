//! 策略的交易请求与回报，不复用市场行情类型。价格单位为万分之一元，数量为股。
use crate::rows::Symbol;

/// 行情、订单簿和交易指令统一使用的买卖方向。
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    /// 买入。
    Buy = 0,
    /// 卖出。
    Sell = 1,
}

impl Side {
    /// 返回委托的对手方向，供逐档撮合和撤单定位使用。
    #[inline]
    pub fn opposite(self) -> Self {
        match self {
            Self::Buy => Self::Sell,
            Self::Sell => Self::Buy,
        }
    }
}

/// 策略提交的限价委托。client_tag 供策略关联自身业务，订单号由交易通道生成。
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct OrderRequest {
    pub symbol: Symbol,
    pub side: Side,
    pub price: i64,
    pub qty: i64,
    pub client_tag: u64,
}

/// 本策略委托当前所处的交易状态。
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrderStatus {
    Accepted,
    Partial,
    Filled,
    Cancelled,
    Rejected,
}

/// 当前委托快照。filled 是累计成交股数，撤单后保留此前成交。
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct OrderUpdate {
    pub order_id: u64,
    pub request: OrderRequest,
    pub status: OrderStatus,
    pub filled: i64,
}

/// 单次成交回报，成交量为本次增量，时间由回调上下文提供。
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Execution {
    pub order_id: u64,
    pub symbol: Symbol,
    pub side: Side,
    pub price: i64,
    pub qty: i64,
}

/// 撤单成功回报。cancelled 只包含撤销的未成交股数。
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct CancelUpdate {
    pub order_id: u64,
    pub cancelled: i64,
}

/// 当前证券的持股数和可卖股数。模拟账户当日买入计入持股，次日方可卖出。
#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct Position {
    /// 最早一笔未平仓买入的交易日（YYYYMMDD）。空仓为 0，部分卖出后随 FIFO 批次更新。
    pub open_date: u32,
    pub qty: i64,
    pub available: i64,
}

/// 以策略名称隔离的资金。可用和冻结金额都以万分之一元计。
#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct Account {
    pub available: i64,
    pub frozen: i64,
}

/// 交易请求失败。模拟通道用 1 表示报单被拒，2 表示没有可撤委托。
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TradeError {
    pub order_id: u64,
    pub error_code: i32,
}
