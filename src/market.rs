//! 逐笔撤销和合成盘口。价格原值为万分之一元，数量为股。
use crate::rows::*;

#[repr(C)]
#[derive(Debug)]
pub struct CancelRow<'a> {
    pub symbol: Symbol,
    pub time: TimeRef<'a>,
    /// 沪市委托编号 / 深市撤单事件的成交编号。
    pub cancel_seq: IdRef<'a>,
    pub order_id: IdRef<'a>,
    /// ASCII B 或 S。
    pub side: u8,
    /// 深市保留 C 行的原始价格（一般为零），不猜测原委托价。
    pub price: PriceRef<'a>,
    pub qty: QtyRef<'a>,
}

impl<'a> CancelRow<'a> {
    /// 从沪市 D 委托借用撤单字段，保持原始价格和数量。
    pub fn from_sh(row: &OrderRow<'a>) -> Option<Self> {
        if row.symbol.market != Market::SH || row.order_type.as_bytes() != b"D" {
            return None;
        }
        Some(Self {
            symbol: row.symbol,
            time: row.time,
            cancel_seq: row.order_seq,
            order_id: row.order_id,
            price: row.order_price,
            qty: row.order_qty,
            side: match row.order_code.as_bytes() {
                b"B" => b'B',
                b"S" => b'S',
                _ => return None,
            },
        })
    }

    /// 从深市 C 记录的非零买卖序号确定母单及方向。
    pub fn from_sz(row: &TradeRow<'a>) -> Option<Self> {
        if row.symbol.market != Market::SZ || row.trade_code.as_bytes() != b"C" {
            return None;
        }
        let nonzero = |id: IdRef<'_>| id.as_bytes().iter().any(|b| matches!(b, b'1'..=b'9'));
        let (side, id) = match (nonzero(row.bid_id), nonzero(row.ask_id)) {
            (true, false) => (b'B', row.bid_id),
            (false, true) => (b'S', row.ask_id),
            _ => return None,
        };
        Some(Self {
            symbol: row.symbol,
            time: row.time,
            cancel_seq: row.trade_seq,
            order_id: id,
            price: row.trade_price,
            qty: row.trade_qty,
            side,
        })
    }
}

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

/// 报价变化时推送。未成交价及空档为零，竞价买卖一档为虚拟价量。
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
