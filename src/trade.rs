//! 策略的交易请求与回报，不复用市场行情类型。价格单位为万分之一元，数量为股。
use crate::行数据::股票代码;

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum 买卖 {
    买入,
    卖出,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct 委托请求 {
    pub 股票代码: 股票代码,
    pub 方向: 买卖,
    pub 价格: i64,
    pub 数量: i64,
    pub 自定义编号: u64,
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum 订单状态 {
    已受理,
    部成,
    已成,
    已撤,
    已拒绝,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct 委托回报 {
    pub 订单号: u64,
    pub 请求: 委托请求,
    pub 状态: 订单状态,
    pub 已成交: i64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct 成交回报 {
    pub 订单号: u64,
    pub 股票代码: 股票代码,
    pub 方向: 买卖,
    pub 价格: i64,
    pub 数量: i64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct 撤单回报 {
    pub 订单号: u64,
    pub 已撤数量: i64,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct 持仓 {
    pub 数量: i64,
    pub 可用: i64,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct 账户资金 {
    pub 可用: i64,
    pub 冻结: i64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct 交易错误 {
    pub 订单号: u64,
    pub 错误码: i32,
}
