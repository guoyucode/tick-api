//! 策略的交易请求与回报，不复用市场行情类型。价格单位为万分之一元，数量为股。
use crate::rows::Symbol;

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Buy,
    Sell,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct OrderRequest {
    pub symbol: Symbol,
    pub side: Side,
    pub price: i64,
    pub qty: i64,
    pub client_tag: u64,
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrderStatus {
    Accepted,
    Partial,
    Filled,
    Cancelled,
    Rejected,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct OrderUpdate {
    pub order_id: u64,
    pub request: OrderRequest,
    pub status: OrderStatus,
    pub filled: i64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Execution {
    pub order_id: u64,
    pub symbol: Symbol,
    pub side: Side,
    pub price: i64,
    pub qty: i64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct CancelUpdate {
    pub order_id: u64,
    pub cancelled: i64,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct Position {
    pub qty: i64,
    pub available: i64,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct Account {
    pub available: i64,
    pub frozen: i64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TradeError {
    pub order_id: u64,
    pub error_code: i32,
}
