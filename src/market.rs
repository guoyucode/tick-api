//! 策略收到的逐笔只借用一份已解析数值行和当前十档，无需重新切列或转换。
pub use crate::rows::CancelRow;
use crate::rows::{OrderRow, Symbol, TradeRow};
use std::ops::Deref;

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Level {
    pub price: i64,
    pub qty: i64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    PreOpen,
    OpeningAuction,
    Morning,
    Lunch,
    Afternoon,
    ClosingAuction,
    Closed,
    Halted,
}

/// 独立推送和主动查询共用的只读十档。未成交价及空档为零，竞价买卖一档为虚拟价量。
#[repr(C)]
#[derive(Debug, PartialEq, Eq)]
pub struct OrderBookView {
    pub symbol: Symbol,
    pub phase: Phase,
    pub prev_close: i64,
    pub open_price: i64,
    pub high_price: i64,
    pub low_price: i64,
    pub last_price: i64,
    pub close_price: i64,
    pub total_volume: i64,
    /// 金额以 128 位整数精确保留，低位在前。
    pub amount_parts: [u64; 2],
    pub bids: [Level; 10],
    pub asks: [Level; 10],
}

impl OrderBookView {
    /// 合并高低两段，恢复精确累计成交额。
    pub fn total_amount(&self) -> i128 {
        (i128::from(self.amount_parts[1]) << 64) | i128::from(self.amount_parts[0])
    }

    /// 在竞价阶段读取虚拟匹配价格。
    pub fn indicative_price(&self) -> Option<i64> {
        matches!(self.phase, Phase::OpeningAuction | Phase::ClosingAuction)
            .then_some(self.bids[0].price)
    }
}

/// 新增委托回调。字段直接读取，数值行和当前盘口的引用都只在本次回调有效。
pub struct Order<'a> {
    /// 可复制数值行用于跨回调保存。
    pub row: &'a OrderRow,
    book: Option<&'a OrderBookView>,
}

impl Deref for Order<'_> {
    type Target = OrderRow;
    /// 直接借用宿主已经解码的新增委托行。
    #[inline]
    fn deref(&self) -> &Self::Target {
        self.row
    }
}

impl<'a> Order<'a> {
    /// 关联数值行和本次事件可见的盘口，未订阅盘口时传 None。
    #[inline]
    pub fn new(row: &'a OrderRow, book: Option<&'a OrderBookView>) -> Self {
        Self { row, book }
    }

    /// 取得本条新增委托处理后的实时盘口，返回的引用仅在当前回调内有效。
    #[inline]
    pub fn orderbook(&self) -> Option<&OrderBookView> {
        self.book
    }
}

/// 市场成交回调。字段直接读取，数值行和当前盘口的引用都只在本次回调有效。
pub struct Trade<'a> {
    /// 可复制数值行用于跨回调保存。
    pub row: &'a TradeRow,
    book: Option<&'a OrderBookView>,
}

impl Deref for Trade<'_> {
    type Target = TradeRow;
    /// 直接借用宿主已经解码的市场成交行。
    #[inline]
    fn deref(&self) -> &Self::Target {
        self.row
    }
}

impl<'a> Trade<'a> {
    /// 关联数值行和本次事件可见的盘口，未订阅盘口时传 None。
    #[inline]
    pub fn new(row: &'a TradeRow, book: Option<&'a OrderBookView>) -> Self {
        Self { row, book }
    }

    /// 取得本条市场成交处理后的实时盘口，返回的引用仅在当前回调内有效。
    #[inline]
    pub fn orderbook(&self) -> Option<&OrderBookView> {
        self.book
    }
}

/// 市场撤单回调。字段直接读取，数值行和当前盘口的引用都只在本次回调有效。
pub struct Cancel<'a> {
    /// 可复制数值行用于跨回调保存。
    pub row: &'a CancelRow,
    book: Option<&'a OrderBookView>,
}

impl Deref for Cancel<'_> {
    type Target = CancelRow;
    /// 直接借用宿主已经解码的市场撤单行。
    #[inline]
    fn deref(&self) -> &Self::Target {
        self.row
    }
}

impl<'a> Cancel<'a> {
    /// 关联数值行和本次事件可见的盘口，未订阅盘口时传 None。
    #[inline]
    pub fn new(row: &'a CancelRow, book: Option<&'a OrderBookView>) -> Self {
        Self { row, book }
    }

    /// 取得本条市场撤单处理后的实时盘口，返回的引用仅在当前回调内有效。
    #[inline]
    pub fn orderbook(&self) -> Option<&OrderBookView> {
        self.book
    }
}
