//! 逐笔撤销和合成盘口。价格原值为万分之一元，数量为股。
use crate::rows::*;
use std::ops::Deref;

/// 沪深统一撤单的跨库视图，只传递母单与价量的原始字节范围。
#[repr(C)]
pub struct CancelInput<'a> {
    symbol: Symbol,
    side: u8,
    time: BytesRef<'a>,
    cancel_seq: BytesRef<'a>,
    order_id: BytesRef<'a>,
    price: BytesRef<'a>,
    qty: BytesRef<'a>,
}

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
    /// 将统一撤单的原始字段借给策略，保留母单号的前导零与空白。
    pub fn input(&self) -> CancelInput<'a> {
        CancelInput {
            symbol: self.symbol,
            side: self.side,
            time: BytesRef::new(self.time.as_bytes()),
            cancel_seq: BytesRef::new(self.cancel_seq.as_bytes()),
            order_id: BytesRef::new(self.order_id.as_bytes()),
            price: BytesRef::new(self.price.as_bytes()),
            qty: BytesRef::new(self.qty.as_bytes()),
        }
    }

    /// 各字段只在策略读取它们时解析，方向已由宿主区分。
    pub(crate) fn from_input(input: &CancelInput<'a>) -> Self {
        Self {
            symbol: input.symbol,
            side: input.side,
            time: TimeRef::new(input.time),
            cancel_seq: IdRef::new(input.cancel_seq),
            order_id: IdRef::new(input.order_id),
            price: PriceRef::new(input.price),
            qty: QtyRef::new(input.qty),
        }
    }

    /// 从沪市 D 委托借用撤单字段，保持原始价格和数量。
    pub fn from_sh(row: &OrderRow<'a>) -> Option<Self> {
        if row.symbol.market != Market::SH || row.order_type.as_bytes() != b"D" {
            return None;
        }
        Some(Self {
            symbol: row.symbol,
            time: row.time.clone(),
            cancel_seq: row.order_seq.clone(),
            order_id: row.order_id.clone(),
            price: row.order_price.clone(),
            qty: row.order_qty.clone(),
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
        let nonzero = |id: &IdRef<'_>| id.as_bytes().iter().any(|b| matches!(b, b'1'..=b'9'));
        let (side, id) = match (nonzero(&row.bid_id), nonzero(&row.ask_id)) {
            (true, false) => (b'B', row.bid_id.clone()),
            (false, true) => (b'S', row.ask_id.clone()),
            _ => return None,
        };
        Some(Self {
            symbol: row.symbol,
            time: row.time.clone(),
            cancel_seq: row.trade_seq.clone(),
            order_id: id,
            price: row.trade_price.clone(),
            qty: row.trade_qty.clone(),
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

/// 当前事件的只读盘口查询入口，只能读取合成十档，没有交易、资金、挂载等权限。
#[repr(C)]
pub struct BookSource<'a> {
    handle: *const std::ffi::c_void,
    read: unsafe extern "C" fn(*const std::ffi::c_void) -> *const OrderBookView,
    lifetime: std::marker::PhantomData<&'a ()>,
}

impl<'a> BookSource<'a> {
    /// 将独立的盘口借用和宿主查询函数绑定到当前事件。
    /// # Safety
    /// read 必须按 T 解释句柄。它只能返回空指针或在借用期内地址稳定的只读十档。
    pub unsafe fn new<T>(
        source: &'a T,
        read: unsafe extern "C" fn(*const std::ffi::c_void) -> *const OrderBookView,
    ) -> Self {
        Self {
            handle: std::ptr::from_ref(source).cast(),
            read,
            lifetime: std::marker::PhantomData,
        }
    }

    /// 只向创建本句柄的宿主读取十档，返回引用不超过当前事件的借用期。
    #[inline]
    fn view(&self) -> Option<&OrderBookView> {
        // SAFETY: 构造器将来源、查询函数和可用期绑定在一起。
        unsafe { (self.read)(self.handle).as_ref() }
    }
}

/// 新增委托。直接读取 `order.order_id` 等原行字段，用 `order.orderbook()` 查询盘口。
pub struct Order<'a> {
    /// 交易所委托号、买卖方向、委托价格和委托数量，直接借用原始字段。
    pub row: &'a OrderRow<'a>,
    book: Option<&'a BookSource<'a>>,
}

impl<'a> Deref for Order<'a> {
    type Target = OrderRow<'a>;

    /// 直接借用原始委托行，访问字段时不复制数据。
    #[inline]
    fn deref(&self) -> &Self::Target {
        self.row
    }
}

impl<'a> Order<'a> {
    /// 关联新增委托与本次事件的盘口，未建簿时传入 None。
    pub fn new(row: &'a OrderRow<'a>, book: Option<&'a BookSource<'a>>) -> Self {
        Self { row, book }
    }

    /// 借用委托处理后的十档、交易阶段和累计价量。未开启合成时返回 None。
    #[inline]
    pub fn orderbook(&self) -> Option<&OrderBookView> {
        self.book.and_then(BookSource::view)
    }
}

/// 市场逐笔成交。直接读取 `trade.trade_price` 等原行字段，用 `trade.orderbook()` 查询盘口。
pub struct Trade<'a> {
    /// 成交编号、买卖母单号、成交价格和成交数量，直接借用原始字段。
    pub row: &'a TradeRow<'a>,
    book: Option<&'a BookSource<'a>>,
}

impl<'a> Deref for Trade<'a> {
    type Target = TradeRow<'a>;

    /// 直接借用原始成交行，保留字段的按需转换能力。
    #[inline]
    fn deref(&self) -> &Self::Target {
        self.row
    }
}

impl<'a> Trade<'a> {
    /// 关联市场逐笔成交与本次事件的盘口，未建簿时传入 None。
    pub fn new(row: &'a TradeRow<'a>, book: Option<&'a BookSource<'a>>) -> Self {
        Self { row, book }
    }

    /// 借用该笔成交处理后的十档、交易阶段和累计价量。未开启合成时返回 None。
    #[inline]
    pub fn orderbook(&self) -> Option<&OrderBookView> {
        self.book.and_then(BookSource::view)
    }
}

/// 沪深市场撤单。直接读取 `cancel.qty` 等撤单字段，用 `cancel.orderbook()` 查询盘口。
pub struct Cancel<'a> {
    /// 被撤母单号、撤单方向、价格和本次撤销数量，直接借用原始字段。
    pub row: &'a CancelRow<'a>,
    book: Option<&'a BookSource<'a>>,
}

impl<'a> Deref for Cancel<'a> {
    type Target = CancelRow<'a>;

    /// 借用沪深统一的撤单行，母单号和数量仍指向原始字段。
    #[inline]
    fn deref(&self) -> &Self::Target {
        self.row
    }
}

impl<'a> Cancel<'a> {
    /// 关联沪深市场撤单与本次事件的盘口，未建簿时传入 None。
    pub fn new(row: &'a CancelRow<'a>, book: Option<&'a BookSource<'a>>) -> Self {
        Self { row, book }
    }

    /// 借用撤单处理后的十档、交易阶段和累计价量。未开启合成时返回 None。
    #[inline]
    pub fn orderbook(&self) -> Option<&OrderBookView> {
        self.book.and_then(BookSource::view)
    }
}
