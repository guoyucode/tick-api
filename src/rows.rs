//! 沪深逐笔和快照的数值接口。只在读取端解释 CSV，策略和订单簿共用解析结果。
//! 报价单位为万分之一元，数量单位为股，快照金额沿用原始整数。原文可从 ctx.raw 读取。
use crate::{R, trade::Side};
use std::{fmt, str::FromStr};

/// 按万得代码后缀识别的市场，不根据证券编号或委托标志推断。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Market {
    /// 沪市，例如 `600000.SH`。
    SH,
    /// 深市，例如 `000001.SZ`。
    SZ,
}

/// 自带市场的证券标识，可直接复制、比较或作为持仓表的键。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(C)]
pub struct Symbol {
    /// 六位数字部分的 `u32` 值。`000001.SZ` 的 `code` 为 `1`，显示完整代码时补齐前导零。
    pub code: u32,
    /// 市场后缀。如 `000001.SZ` 对应 [`Market::SZ`]，与同号的 [`Market::SH`] 分开。
    pub market: Market,
}

impl fmt::Display for Symbol {
    // 按原始数据约定格式化，保持外部标识兼容。
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:06}.{:?}", self.code, self.market)
    }
}

// 检查六位数字并直接累加为证券代码。
#[inline]
fn parse_code(raw: &[u8]) -> R<u32> {
    let digits: &[u8; 6] = raw.try_into().map_err(|_| "证券代码需要六位数字")?;
    let mut value = 0;
    for &b in digits {
        let digit = b.wrapping_sub(b'0');
        if digit > 9 {
            return Err("证券代码包含非数字".into());
        }
        value = value * 10 + u32::from(digit);
    }
    Ok(value)
}

impl Symbol {
    /// 将六位数字和大写市场后缀转为独立的证券标识。格式不符时返回错误。
    ///
    /// ```
    /// use tick_api::rows::{Market, Symbol};
    /// let stock = Symbol::parse(b"000001.SZ")?;
    /// assert_eq!((stock.code, stock.market), (1, Market::SZ));
    /// assert_eq!(stock.to_string(), "000001.SZ");
    /// # Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
    /// ```
    /// 优先检查后缀，再转换六位股票代码。
    #[inline]
    pub fn parse(raw: &[u8]) -> R<Self> {
        let (digit, suffix) = raw.split_at_checked(6).ok_or("万得代码过短")?;
        let market = match suffix {
            b".SH" => Market::SH,
            b".SZ" => Market::SZ,
            _ => return Err("万得代码需要 .SH 或 .SZ 后缀".into()),
        };
        Ok(Self {
            code: parse_code(digit)?,
            market,
        })
    }
}

// 优先复用万得代码中的六位数字，必要时单独校验交易所代码。
#[inline]
fn parse_symbols(wind: &[u8], exchange: &[u8]) -> R<(Symbol, u32)> {
    let symbol = Symbol::parse(wind)?;
    // 通常两列数字部分相同，直接复用。分别提供的两列不一致时仍保留各自的值。
    let exchange_code = if exchange == &wind[..6] {
        symbol.code
    } else {
        parse_code(exchange)?
    };
    Ok((symbol, exchange_code))
}

/// 只借用原始字节。不要求 UTF-8 或 NUL 结尾，空字段也保存有效的切片指针。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct BytesRef<'a> {
    ptr: *const u8,
    len: usize,
    borrow: std::marker::PhantomData<&'a [u8]>,
}

impl<'a> BytesRef<'a> {
    // 记录字节起点与长度，借用期和源数据一致。
    #[inline]
    pub const fn new(bytes: &'a [u8]) -> Self {
        Self {
            ptr: bytes.as_ptr(),
            len: bytes.len(),
            borrow: std::marker::PhantomData,
        }
    }

    /// 借用原始字段字节，不分配和转码。
    #[inline]
    pub fn as_bytes(self) -> &'a [u8] {
        // SAFETY: 字段私有，安全构造只接受同寿命切片。外部调用者须满足同一借用契约。
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

impl fmt::Debug for BytesRef<'_> {
    // 按原始数据约定格式化，保持外部标识兼容。
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.as_bytes().fmt(f)
    }
}

// SAFETY: 等同于共享的不可变字节切片，不能通过该类型修改或释放内存。
unsafe impl Send for BytesRef<'_> {}
unsafe impl Sync for BytesRef<'_> {}

/// 解析允许省略前导零的时间并检查时分秒范围。
#[inline]
pub fn parse_time_bytes(text: &[u8]) -> Option<u32> {
    if text.is_empty() || text.len() > 9 {
        return None;
    }
    let mut time = 0;
    for &byte in text {
        let digit = byte.wrapping_sub(b'0');
        if digit > 9 {
            return None;
        }
        time = time * 10 + u32::from(digit);
    }
    (time < 240000000 && time / 100000 % 100 < 60 && time / 1000 % 100 < 60).then_some(time)
}

// 常用列不超过 18 位，累加过程在 u64 范围内，只需在末尾检查目标类型的范围。
#[inline]
fn integer<T: FromStr + TryFrom<u64>>(raw: &[u8]) -> Option<T> {
    if raw.len() > 18 || !raw.first()?.is_ascii_digit() {
        // 负值、有符号前缀和长整数由标准库检查边界。
        return str::from_utf8(raw).ok()?.parse().ok();
    }
    let mut value = 0u64;
    for &byte in raw {
        let digit = byte.wrapping_sub(b'0');
        if digit > 9 {
            return None;
        }
        value = value * 10 + u64::from(digit);
    }
    T::try_from(value).ok()
}

// 读取八位日期整数，日历有效性由宿主检查。
#[inline]
fn parse_date(raw: &[u8]) -> Option<u32> {
    if raw.len() != 8 || !raw[0].is_ascii_digit() {
        return None;
    }
    integer(raw)
}

/// 定价类型。沪市 A 只公布新增挂量，按公布的限价入簿，不推断原主动单的定价方式。
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrderType {
    /// 沪市 A 或深市 0、2。
    Limit = 0,
    /// 深市 1。无法从该标志确定更细的市价指令。
    Market = 1,
    /// 深市 U，使用本方最优价。
    OwnBest = 2,
    /// 仅供能明确标识对手方最优的行情源使用。
    OppositeBest = 3,
    /// 未识别的定价方式不作为限价单撮合。
    Unknown = 255,
}

/// 逐笔成交的主动方。集合竞价可能没有方向，不能默认为主动买入。
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Aggressor {
    Unknown = 0,
    Buy = 1,
    Sell = 2,
}

impl Aggressor {
    /// 把原始 B、S 标志转成枚举。空列、N、空格、零字节等不表示买卖。
    #[inline]
    fn parse(raw: &[u8]) -> Self {
        match raw {
            b"B" => Self::Buy,
            b"S" => Self::Sell,
            _ => Self::Unknown,
        }
    }

    /// 只有明确的主动成交可以用买卖方向定位被动方。
    #[inline]
    pub fn side(self) -> Option<Side> {
        match self {
            Self::Buy => Some(Side::Buy),
            Self::Sell => Some(Side::Sell),
            Self::Unknown => None,
        }
    }
}

/// 新增委托。宿主对同一条记录只构造一份数值，盘口和策略均借用这份数据。
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrderRow {
    /// 证券标识，例如 000001.SZ。
    pub symbol: Symbol,
    /// CSV 第二列的六位数字代码，保留与万得代码不同的值。
    pub exchange_code: u32,
    /// 交易日期 YYYYMMDD。
    pub date: u32,
    /// 委托时间 HHMMSSmmm。
    pub time: u32,
    /// 委托事件序号。沪市历史日包中可能缺失，记为 0。
    pub seq: u64,
    /// 交易所委托号，用于定位后续成交和撤单。
    pub id: u64,
    /// 定价类型，例如 OrderType::Limit。
    pub kind: OrderType,
    /// 买卖方向，Side::Buy 或 Side::Sell。
    pub side: Side,
    /// 源文件委托价，114300 表示 11.43 元。市价单可能为 0。
    pub price: i64,
    /// 新增挂单股数。沪市通常只包含主动成交后的余量。
    pub qty: i64,
}

/// 市场成交。买卖两侧的母单号与成交事件序号分别保存。
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TradeRow {
    /// 证券标识。
    pub symbol: Symbol,
    /// CSV 第二列的六位数字代码。
    pub exchange_code: u32,
    /// 交易日期 YYYYMMDD。
    pub date: u32,
    /// 成交时间 HHMMSSmmm。
    pub time: u32,
    /// 成交事件序号，沪市历史记录允许为 0。
    pub seq: u64,
    /// 叫买委托号。
    pub bid_id: u64,
    /// 叫卖委托号。
    pub ask_id: u64,
    /// 原始 BS 标志对应的主动方向，集合成交扣量规则由撮合层决定。
    pub aggressor: Aggressor,
    /// 实际成交价，万分之一元。
    pub price: i64,
    /// 本次成交股数。
    pub qty: i64,
}

/// 沪市 D 和深市 C 转成同一种撤单，事件序号与被撤委托号含义不同。
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CancelRow {
    /// 证券标识。
    pub symbol: Symbol,
    /// 交易日期 YYYYMMDD。
    pub date: u32,
    /// 撤单时间 HHMMSSmmm。
    pub time: u32,
    /// 沪市的委托编号或深市的成交编号。
    pub seq: u64,
    /// 被撤销的交易所委托号。
    pub id: u64,
    /// 被撤销委托的买卖方向。
    pub side: Side,
    /// 撤单行的原始价格，未提供时为 0，不反推原挂价。
    pub price: i64,
    /// 本次撤销股数。
    pub qty: i64,
}

/// 沪市 S 行只携带状态，没有委托方向。保留原始状态字节供宿主解释。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusRow {
    pub symbol: Symbol,
    pub time: u32,
    pub seq: u64,
    pub state: u8,
}

/// 文件中的逐笔记录。先区分业务类型，再将相应的数值行借给撮合与回调层。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tick {
    Order(OrderRow),
    Trade(TradeRow),
    Cancel(CancelRow),
    Status(StatusRow),
}

/// 按固定列数切分原始字节，允许最后多一个空列。切片只在本次解析期间使用。
#[inline]
fn split_fields<const N: usize>(raw: &[u8]) -> R<[&[u8]; N]> {
    let mut fields = [&[][..]; N];
    let mut parts = raw.split(|&b| b == b',');
    for field in &mut fields {
        *field = parts.next().ok_or("L2 数据行列数不足")?;
    }
    if let Some(tail) = parts.next()
        && (!tail.is_empty() || parts.next().is_some())
    {
        return Err("L2 数据行列数过多".into());
    }
    Ok(fields)
}

/// 原始行情数字直接转为整数，非法内容按零展示。盘口对必需的价量另做校验。
#[inline]
fn number<T: FromStr + TryFrom<u64> + Default>(field: &[u8]) -> T {
    integer(field).unwrap_or_default()
}

/// 沪市历史逐笔允许空白单号。未知的非空内容不能和匿名委托混用。
#[inline]
fn id(raw: &[u8]) -> R<u64> {
    if raw.is_empty() || raw[0].is_ascii_whitespace() && raw.trim_ascii().is_empty() {
        return Ok(0);
    }
    integer(raw).ok_or_else(|| format!("无效逐笔编号 {:?}", String::from_utf8_lossy(raw)).into())
}

/// 只接受明确的方向，防止将状态行或未知标志当作买单。
#[inline]
fn side(raw: &[u8]) -> R<Side> {
    match raw {
        b"B" => Ok(Side::Buy),
        b"S" => Ok(Side::Sell),
        _ => Err(format!("未知买卖方向 {raw:?}").into()),
    }
}

impl Tick {
    /// 文件事件序号。撤单的母单号另存为 id，不能作为通道序号使用。
    #[inline]
    pub fn seq(&self) -> u64 {
        match self {
            Self::Order(o) => o.seq,
            Self::Trade(t) => t.seq,
            Self::Cancel(c) => c.seq,
            Self::Status(s) => s.seq,
        }
    }

    /// 读取委托文件中的新增、沪市撤单或状态行。
    #[inline]
    pub fn parse_order(raw: &[u8]) -> R<Self> {
        Self::decode_order(raw, None)
    }

    /// 归并器已经校验本行时间，直接复用，避免再次解析时间列。
    #[inline]
    pub fn order_at(raw: &[u8], time: u32) -> R<Self> {
        Self::decode_order(raw, Some(time))
    }

    /// 按市场解释新增类型，先分离沪市状态行，不能把 X、I、O、J 当作委托方向。
    #[inline]
    fn decode_order(raw: &[u8], at: Option<u32>) -> R<Self> {
        let f = split_fields::<10>(raw)?;
        let (symbol, exchange_code) = parse_symbols(f[0], f[1])?;
        let time = at.unwrap_or_else(|| parse_time_bytes(f[3]).unwrap_or_default());
        let seq = id(f[4])?;
        // 部分非 A 股日包也使用 A/D/S 格式。先按消息类型分流，不能把状态 I 当买卖方向。
        if f[6] == b"S" {
            return Ok(Self::Status(StatusRow {
                symbol,
                time,
                seq,
                state: f[7].first().copied().unwrap_or_default(),
            }));
        }
        let date = parse_date(f[2]).unwrap_or_default();
        let id = id(f[5])?;
        let side = side(f[7])?;
        let qty = number(f[9]);
        let price = number(f[8]);
        let kind = match (symbol.market, f[6]) {
            (_, b"D") => {
                return Ok(Self::Cancel(CancelRow {
                    symbol,
                    date,
                    time,
                    seq,
                    id,
                    side,
                    price,
                    qty,
                }));
            }
            (_, b"A") | (Market::SZ, b"0" | b"2") => OrderType::Limit,
            (Market::SZ, b"1") => OrderType::Market,
            (Market::SZ, b"U") => OrderType::OwnBest,
            _ => OrderType::Unknown,
        };
        Ok(Self::Order(OrderRow {
            symbol,
            exchange_code,
            date,
            time,
            seq,
            id,
            kind,
            side,
            price,
            qty,
        }))
    }

    /// 读取成交文件中的真实成交或深市撤单。
    #[inline]
    pub fn parse_trade(raw: &[u8]) -> R<Self> {
        Self::decode_trade(raw, None)
    }

    /// 复用本批已经解析的时间。深市 C 行以非零的那一侧确定母单号和方向。
    #[inline]
    pub fn trade_at(raw: &[u8], time: u32) -> R<Self> {
        Self::decode_trade(raw, Some(time))
    }

    /// 成交文件的委托代码不代表主动方向，主动方只取 BS 标志。
    #[inline]
    fn decode_trade(raw: &[u8], at: Option<u32>) -> R<Self> {
        let f = split_fields::<12>(raw)?;
        let (symbol, exchange_code) = parse_symbols(f[0], f[1])?;
        let time = at.unwrap_or_else(|| parse_time_bytes(f[3]).unwrap_or_default());
        let date = parse_date(f[2]).unwrap_or_default();
        let seq = id(f[4])?;
        let ask_id = id(f[10])?;
        let bid_id = id(f[11])?;
        let price = number(f[8]);
        let qty = number(f[9]);
        if symbol.market == Market::SZ && f[5] == b"C" {
            let (side, id) = match (bid_id, ask_id) {
                (buy, 0) if buy != 0 => (Side::Buy, buy),
                (0, sell) if sell != 0 => (Side::Sell, sell),
                _ => return Err("深市撤单应当只有一个非零母单号".into()),
            };
            return Ok(Self::Cancel(CancelRow {
                symbol,
                date,
                time,
                seq,
                id,
                side,
                price,
                qty,
            }));
        }
        Ok(Self::Trade(TradeRow {
            symbol,
            exchange_code,
            date,
            time,
            seq,
            bid_id,
            ask_id,
            aggressor: Aggressor::parse(f[7]),
            price,
            qty,
        }))
    }
}

impl OrderRow {
    /// 委托文件的原始列序。
    pub const HEADER: &'static str =
        "万得代码,交易所代码,自然日,时间,委托编号,交易所委托号,委托类型,委托代码,委托价格,委托数量";

    /// 仅读取新增委托。处理整份委托文件时使用 Tick::parse_order 分流撤单和状态。
    pub fn parse(raw: &[u8]) -> R<Self> {
        match Tick::parse_order(raw)? {
            Tick::Order(row) => Ok(row),
            _ => Err("该行并非新增委托".into()),
        }
    }
}

impl TradeRow {
    /// 成交文件的原始列序。
    pub const HEADER: &'static str = "万得代码,交易所代码,自然日,时间,成交编号,成交代码,委托代码,BS标志,成交价格,成交数量,叫卖序号,叫买序号";

    /// 仅读取成交。处理整份成交文件时使用 Tick::parse_trade 分流深市撤单。
    pub fn parse(raw: &[u8]) -> R<Self> {
        match Tick::parse_trade(raw)? {
            Tick::Trade(row) => Ok(row),
            _ => Err("该行并非成交".into()),
        }
    }

    /// 沪市编号缺失且价量不完整的行只占位，编号为零但价量正常的成交仍然生效。
    #[inline]
    pub fn is_sh_placeholder(&self) -> bool {
        self.symbol.market == Market::SH && self.seq == 0 && (self.price == 0 || self.qty == 0)
    }
}

/// 原始行情快照。所有数值在进入回调前已完成转换，十档下标从 0 开始。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct QuoteRow {
    /// 含市场的证券标识。直接取 `quote.symbol` 得到 `symbol`，显示为 `000001.SZ`。
    pub symbol: Symbol,
    /// 源文件第二列的六位数字代码。`quote.exchange_code` 为 `1_u32`，原文为 `000001`。
    pub exchange_code: u32,
    /// 自然日，格式为 `YYYYMMDD`。`quote.date` 得到 `20260105`（`u32`）。
    pub date: u32,
    /// 原文 `093003000` 表示 09:30:03.000。`quote.time` 得到 `93_003_000`（`u32`）。
    pub time: u32,
    /// 快照记录的成交价。`quote.price` 得到 `114_400`（`i64`）。
    pub price: i64,
    /// 快照成交量，允许负值，另见 `total_volume`。`quote.volume` 得到 `288_700`（`i64`）。
    pub volume: i64,
    /// 快照成交额原值，另见 `total_amount`。`quote.amount` 得到 `3_301_481`（`i64`）。
    pub amount: i64,
    /// 快照记录的成交笔数。`quote.trade_count` 得到 `400`（`u64`）。
    pub trade_count: u64,
    /// IOPV 指标的原始整数。`quote.iopv` 得到 `0`（`i64`）。
    pub iopv: i64,
    /// 原始成交标志首字节，缺失为 0，完整原文可从 ctx.raw 获取。
    pub trade_flag: u8,
    /// 快照的 BS 标志，缺失为 Unknown。
    pub aggressor: Aggressor,
    /// 截至该快照的当日累计成交量。`quote.total_volume` 得到 `762_850`（`i64`）。
    pub total_volume: i64,
    /// 截至该快照的当日累计成交额。`quote.total_amount` 得到 `8_717_770`（`i64`）。
    pub total_amount: i64,
    /// 截至该快照的当日最高价。`quote.high_price` 得到 `114_500`（`i64`）。
    pub high_price: i64,
    /// 截至该快照的当日最低价。`quote.low_price` 得到 `114_200`（`i64`）。
    pub low_price: i64,
    /// 当日开盘价。`quote.open_price` 得到 `114_200`（`i64`）。
    pub open_price: i64,
    /// 文件给出的前收盘价。`quote.prev_close` 得到 `114_100`（`i64`）。
    pub prev_close: i64,
    /// 卖盘各档申报价格（`i64`）。`quote.ask_prices[0]` 得到 `114_400`，第十档 `[9]` 为 `115_300`。
    pub ask_prices: [i64; 10],
    /// 卖盘各档申报数量（`i64`）。`quote.ask_sizes[0]` 得到 `47_600`，第十档 `[9]` 为 `214_100`。
    pub ask_sizes: [i64; 10],
    /// 买盘各档申报价格（`i64`）。`quote.bid_prices[0]` 得到 `114_300`，第十档 `[9]` 为 `113_400`。
    pub bid_prices: [i64; 10],
    /// 买盘各档申报数量（`i64`）。`quote.bid_sizes[0]` 得到 `388_300`，第十档 `[9]` 为 `279_400`。
    pub bid_sizes: [i64; 10],
    /// 快照给出的卖方加权平均价。`quote.weighted_ask` 得到 `118_500`（`i64`）。
    pub weighted_ask: i64,
    /// 快照给出的买方加权平均价。`quote.weighted_bid` 得到 `112_900`（`i64`）。
    pub weighted_bid: i64,
    /// 快照给出的卖方总量，直接取原列。`quote.total_ask` 得到 `13_043_275`（`i64`）。
    pub total_ask: i64,
    /// 快照给出的买方总量，直接取原列。`quote.total_bid` 得到 `9_702_750`（`i64`）。
    pub total_bid: i64,
    /// 不加权指数原值。`quote.unweighted_index` 得到 `0`（`i64`）。
    pub unweighted_index: i64,
    /// 快照中的品种总数。`quote.instruments` 得到 `0`（`u64`）。
    pub instruments: u64,
    /// 快照中的上涨品种数。`quote.rising` 得到 `0`（`u64`）。
    pub rising: u64,
    /// 快照中的下跌品种数。`quote.falling` 得到 `0`（`u64`）。
    pub falling: u64,
    /// 快照中的持平品种数。`quote.unchanged` 得到 `0`（`u64`）。
    pub unchanged: u64,
    /// 自第三列开始的数值异常位图，供离线核验区分缺失值和真实零值。
    pub invalid_fields: u64,
}

/// 快照直接借用已解析的行，不再套任意生命周期参数。
pub type Quote = QuoteRow;

/// 快照的整数列解析失败时保留零值并记下列号，便于离线核验识别缺失数据。
#[inline]
fn quote_value<T: FromStr + TryFrom<u64> + Default>(
    f: &[&[u8]; 66],
    i: usize,
    invalid: &mut u64,
) -> T {
    integer(f[i]).unwrap_or_else(|| {
        *invalid |= 1 << (i - 2);
        T::default()
    })
}

impl QuoteRow {
    /// 以下掩码用于严格校验，位 0 对应自然日，位 63 对应持平品种数。
    pub const PRICE: u64 = 1 << 2;
    /// 快照本次成交量和笔数。
    pub const VOLUME_AND_COUNT: u64 = (1 << 3) | (1 << 5);
    /// 当日累计成交量。
    pub const TOTAL_VOLUME: u64 = 1 << 9;
    /// 当日最高、最低和开盘价。
    pub const DAILY_PRICES: u64 = 0b111 << 11;
    /// 买卖十档的全部价格和数量。
    pub const DEPTH: u64 = ((1u64 << 40) - 1) << 15;
    /// 叫卖和叫买总量。
    pub const TOTAL_SIZES: u64 = 0b11 << 57;

    /// 只检查使用到的字段组，异常数字与有效零值可在离线核对时区分。
    #[inline]
    pub fn valid(&self, fields: u64) -> bool {
        self.invalid_fields & fields == 0
    }

    /// 快照文件的原始列序。
    pub const HEADER: &'static str = "万得代码,交易所代码,自然日,时间,成交价,成交量,成交额,成交笔数,IOPV,成交标志,BS标志,当日累计成交量,当日成交额,最高价,最低价,开盘价,前收盘,申卖价1,申卖价2,申卖价3,申卖价4,申卖价5,申卖价6,申卖价7,申卖价8,申卖价9,申卖价10,申卖量1,申卖量2,申卖量3,申卖量4,申卖量5,申卖量6,申卖量7,申卖量8,申卖量9,申卖量10,申买价1,申买价2,申买价3,申买价4,申买价5,申买价6,申买价7,申买价8,申买价9,申买价10,申买量1,申买量2,申买量3,申买量4,申买量5,申买量6,申买量7,申买量8,申买量9,申买量10,加权平均叫卖价,加权平均叫买价,叫卖总量,叫买总量,不加权指数,品种总数,上涨品种数,下跌品种数,持平品种数";

    /// 仅读取证券代码和前收盘，不解析十档，供关闭快照推送时初始化深市订单簿。
    pub fn previous_close(raw: &[u8]) -> R<(Symbol, i64)> {
        let mut fields = raw.split(|&c| c == b',');
        let code = Symbol::parse(fields.next().ok_or("行情缺少代码")?)?;
        let price = fields.nth(15).and_then(integer).ok_or("前收盘无效")?;
        Ok((code, price))
    }

    /// 完整解析一张快照。金额、数量和价格沿用原始整数单位。
    #[inline]
    pub fn parse(raw: &[u8]) -> R<Self> {
        Self::decode(raw, None)
    }

    /// 复用宿主已校验的归并时间。
    #[inline]
    pub fn at(raw: &[u8], time: u32) -> R<Self> {
        Self::decode(raw, Some(time))
    }

    /// 首两列为代码，数值字段从第三列开始，四组十档沿用原始顺序。
    #[inline]
    fn decode(raw: &[u8], at: Option<u32>) -> R<Self> {
        let f = split_fields::<66>(raw)?;
        let (symbol, exchange_code) = parse_symbols(f[0], f[1])?;
        let mut invalid = 0u64;
        let date = parse_date(f[2]).unwrap_or_else(|| {
            invalid |= 1;
            0
        });
        let time = at.or_else(|| parse_time_bytes(f[3])).unwrap_or_else(|| {
            invalid |= 2;
            0
        });
        Ok(Self {
            symbol,
            exchange_code,
            date,
            time,
            price: quote_value(&f, 4, &mut invalid),
            volume: quote_value(&f, 5, &mut invalid),
            amount: quote_value(&f, 6, &mut invalid),
            trade_count: quote_value(&f, 7, &mut invalid),
            iopv: quote_value(&f, 8, &mut invalid),
            trade_flag: f[9].first().copied().unwrap_or_default(),
            aggressor: Aggressor::parse(f[10]),
            total_volume: quote_value(&f, 11, &mut invalid),
            total_amount: quote_value(&f, 12, &mut invalid),
            high_price: quote_value(&f, 13, &mut invalid),
            low_price: quote_value(&f, 14, &mut invalid),
            open_price: quote_value(&f, 15, &mut invalid),
            prev_close: quote_value(&f, 16, &mut invalid),
            ask_prices: std::array::from_fn(|j| quote_value(&f, 17 + j, &mut invalid)),
            ask_sizes: std::array::from_fn(|j| quote_value(&f, 27 + j, &mut invalid)),
            bid_prices: std::array::from_fn(|j| quote_value(&f, 37 + j, &mut invalid)),
            bid_sizes: std::array::from_fn(|j| quote_value(&f, 47 + j, &mut invalid)),
            weighted_ask: quote_value(&f, 57, &mut invalid),
            weighted_bid: quote_value(&f, 58, &mut invalid),
            total_ask: quote_value(&f, 59, &mut invalid),
            total_bid: quote_value(&f, 60, &mut invalid),
            unweighted_index: quote_value(&f, 61, &mut invalid),
            instruments: quote_value(&f, 62, &mut invalid),
            rising: quote_value(&f, 63, &mut invalid),
            falling: quote_value(&f, 64, &mut invalid),
            unchanged: quote_value(&f, 65, &mut invalid),

            invalid_fields: invalid,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 数值行脱离原始缓冲区后仍可读取；市场和六位字符串表示保持不变。
    #[test]
    fn owned_numbers() -> R {
        let o = {
            let bytes = b"600000.SH,600000,20260105,091500000,0,74,A,B,103800,100".to_vec();
            OrderRow::parse(&bytes)?
        };
        assert_eq!(
            (o.symbol.to_string(), o.exchange_code),
            ("600000.SH".into(), 600000)
        );
        assert_eq!((o.date, o.time, o.seq, o.id), (20260105, 91_500_000, 0, 74));
        assert_eq!(
            (o.kind, o.side, o.price, o.qty),
            (OrderType::Limit, Side::Buy, 103800, 100)
        );
        assert_eq!(Symbol::parse(b"000001.SZ")?.to_string(), "000001.SZ");
        for code in ["", "00001.SZ", "0000A1.SH", "000001", "000001.XY"] {
            assert!(Symbol::parse(code.as_bytes()).is_err());
        }
        Ok(())
    }

    /// 沪市状态行不能被派发为买卖，沪市空序号与空母单号按零处理。
    #[test]
    fn sh_messages() -> R {
        let Tick::Status(status) =
            Tick::parse_order(b"600000.SH,600000,20260105,91500000,,,S,X,,")?
        else {
            panic!("缺少状态行")
        };
        assert_eq!(status.state, b'X');
        let row = OrderRow::parse(b"600000.SH,600000,20260105,91500000,, ,A,S,103800,100,")?;
        assert_eq!((row.seq, row.id, row.side), (0, 0, Side::Sell));
        assert!(OrderRow::parse(b"600000.SH,600000,20260105,91500000,,,A,?,103800,100").is_err());
        Ok(())
    }

    /// 深市 1 只表明市价类型，不能把它直接推断成对手方最优。
    #[test]
    fn sz_pricing() -> R {
        for (ty, kind) in [
            ("0", OrderType::Limit),
            ("2", OrderType::Limit),
            ("1", OrderType::Market),
            ("U", OrderType::OwnBest),
            ("?", OrderType::Unknown),
        ] {
            let raw = format!("000001.SZ,000001,20260105,093000000,0,1,{ty},S,10000,50");
            let row = OrderRow::parse(raw.as_bytes())?;
            assert_eq!(row.kind, kind);
            assert_eq!(row.side, Side::Sell);
        }
        Ok(())
    }

    /// 主动方向对照 BS 列，集合无方向以及缺少编号的真实成交都要保留。
    #[test]
    fn trade_direction() -> R {
        for (bs, aggressor) in [
            ("B", Aggressor::Buy),
            ("S", Aggressor::Sell),
            (" ", Aggressor::Unknown),
            ("N", Aggressor::Unknown),
            ("", Aggressor::Unknown),
            ("\0", Aggressor::Unknown),
        ] {
            let raw = format!("600000.SH,600000,20260105,093000000,,0,0,{bs},12300,140,12,17");
            let row = TradeRow::parse(raw.as_bytes())?;
            assert_eq!(
                (row.seq, row.aggressor, row.ask_id, row.bid_id),
                (0, aggressor, 12, 17)
            );
            assert!(!row.is_sh_placeholder());
        }
        Ok(())
    }

    /// 检查字段对齐、有符号股数、累计金额以及只取首行前收的专用路径。
    #[test]
    fn quote_depth_and_negatives() -> R {
        let mut f = (0..66).map(|i| i.to_string()).collect::<Vec<_>>();
        f[0] = "588000.SZ".into();
        f[1] = "588000".into();
        f[2] = "20260105".into();
        f[5] = "-4291663196".into();
        f[12] = "5632691456".into();
        let raw = f.join(",");
        let q = Quote::parse(raw.as_bytes())?;
        assert_eq!(q.volume, -4_291_663_196);
        assert_eq!(q.total_amount, 5_632_691_456);
        assert_eq!(
            (
                q.ask_prices[0],
                q.ask_sizes[9],
                q.bid_prices[0],
                q.bid_sizes[9],
                q.unchanged
            ),
            (17, 36, 37, 56, 65)
        );
        assert_eq!(q.invalid_fields, 0);
        assert_eq!(QuoteRow::previous_close(raw.as_bytes())?, (q.symbol, 16));
        f[4] = "bad".into();
        f[65] = "-1".into();
        let q = QuoteRow::parse(f.join(",").as_bytes())?;
        assert_eq!(
            (q.price, q.unchanged, q.invalid_fields),
            (0, 0, (1 << 2) | (1u64 << 63))
        );
        Ok(())
    }

    /// 校验列数与越界整数，空价格可用于无报价消息。
    #[test]
    fn malformed_columns() -> R {
        assert!(OrderRow::parse(b"a,b,c").is_err());
        assert!(OrderRow::parse(b"600000.SH,600000,c,d,e,f,g,h,i,j,k").is_err());
        let row = OrderRow::parse(
            b"600000.SH,600000,20260105,096000000,0,18446744073709551615,A,B,bad,",
        )?;
        assert_eq!((row.id, row.time, row.price, row.qty), (u64::MAX, 0, 0, 0));
        // 常用短数字与超长数字走不同分支，均须检查格式和目标类型的边界。
        assert_eq!(integer::<u32>(b"4294967296"), None);
        assert_eq!(integer::<i64>(b"2x"), None);
        assert_eq!(
            integer::<u64>(b"999999999999999999"),
            Some(999_999_999_999_999_999)
        );
        assert_eq!(parse_date(b"+0260105"), None);
        assert_eq!(integer::<u64>(b"18446744073709551616"), None);
        assert_eq!(integer::<i64>(b"-9223372036854775808"), Some(i64::MIN));
        Ok(())
    }
}
