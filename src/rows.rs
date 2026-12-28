//! 万得 L2 简单逗号分隔格式。证券代码直接转值，其余字段借用行缓冲区。
//! 三种解析器按固定列序工作，流式读取器在打开每个文件时校验一次表头。
//!
//! [`OrderRow`]、[`TradeRow`]、[`QuoteRow`] 的字段示例对应 2026-01-05 的
//! `000001.SZ` 样本。在 tick-backtest 仓库运行 `cargo run --example fields` 可以逐列核对结果。
//!
//! - `symbol` 和 `exchange_code` 直接取值。策略用 `*order.order_price` 按需取值，失败时返回默认值。
//!   严格校验用 `.to_value()?`，查看原文用 `.as_bytes()`。同一字段重复访问共用一次解析。
//! - 价格、数量、金额、指数保留源文件整数和符号，不换算单位。
//! - 数字和 [`Symbol`] 可跨回调保存。字符串和字节切片只在原始行有效期间可用。

use crate::R;
use std::{cell::OnceCell, fmt, ops::Deref, str::FromStr};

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

// 借用数字文本并检查目标整数的取值范围。
#[inline]
fn integer<T: FromStr>(raw: &[u8]) -> Option<T> {
    str::from_utf8(raw).ok()?.parse().ok()
}

// 读取八位日期整数，日历有效性由宿主检查。
#[inline]
fn parse_date(raw: &[u8]) -> Option<u32> {
    if raw.len() != 8 || !raw.iter().all(u8::is_ascii_digit) {
        return None;
    }
    integer(raw)
}

// 保留原始标志文本中的空格、空串和零字节。
#[inline]
fn flag(raw: &[u8]) -> Option<&str> {
    // 不擅自合并空字段、空格、零字节和字符 '0'。
    str::from_utf8(raw).ok()
}

/// 仅在转换失败时格式化错误，正常读取字段无需分配字符串。
#[cold]
fn field_error(kind: &str, raw: &[u8]) -> Box<dyn std::error::Error + Send + Sync> {
    format!("{kind} 无法转换 {:?}", String::from_utf8_lossy(raw)).into()
}

/// 原始字段的解码规则。类型在编译期确定，不在每个字段内保存函数指针。
pub trait FieldKind<'a>: Copy + fmt::Debug {
    /// 数值按值返回，文本继续借用这一行的原始字节。
    type Value: Copy + Default + fmt::Debug;
    /// 解码失败时用原字段类型定位问题。
    const NAME: &'static str;
    /// 按该字段的格式解析，失败时由 FieldRef 统一补充错误信息。
    const PARSE: fn(&'a [u8]) -> Option<Self::Value>;
}

/// 原始字节始终借用 CSV，各字段只在第一次读取值时解析，互不影响。
/// 解引用使用默认值，严格读取仍能区分非法内容和有效的零值。
///
/// ```
/// use tick_api::rows::OrderRow;
/// let order = OrderRow::parse(b"000001.SZ,000001,20260105,093001000,0,56,0,B,bad,100")?;
/// let id: u64 = *order.order_id;
/// let flag: &str = *order.order_code;
/// assert_eq!((id, flag, *order.order_price), (56, "B", 0));
/// assert!(order.order_price.to_value().is_err());
/// # Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
/// ```
#[derive(Clone, Debug)]
pub struct FieldRef<'a, K: FieldKind<'a>> {
    raw: BytesRef<'a>,
    parsed: OnceCell<(K::Value, bool)>,
}

impl<'a, K: FieldKind<'a>> FieldRef<'a, K> {
    /// 切列时只保存字节范围，未访问的字段无需解析。
    #[inline]
    pub(crate) fn new(raw: BytesRef<'a>) -> Self {
        Self {
            raw,
            parsed: OnceCell::new(),
        }
    }

    /// 保留空格、前导零和零字节，不触发转换。
    #[inline]
    pub fn as_bytes(&self) -> &'a [u8] {
        self.raw.as_bytes()
    }

    /// 同一字段的宽松和严格读取共享解析结果，包括失败状态。
    #[inline]
    fn parsed(&self) -> &(K::Value, bool) {
        self.parsed
            .get_or_init(|| match (K::PARSE)(self.as_bytes()) {
                Some(value) => (value, true),
                None => (K::Value::default(), false),
            })
    }

    /// 按需读取，格式无效时报告原始内容供撮合与数据校验使用。
    #[inline]
    pub fn to_value(&self) -> R<K::Value> {
        let &(value, valid) = self.parsed();
        valid
            .then_some(value)
            .ok_or_else(|| field_error(K::NAME, self.as_bytes()))
    }
}

impl<'a, K: FieldKind<'a>> Deref for FieldRef<'a, K> {
    type Target = K::Value;

    /// 供策略用星号直接取值，非法数字为零，非法 UTF-8 为空串。
    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.parsed().0
    }
}

/// 独立的类型标记使相同整数宽度的价格、数量和金额仍是不同的字段类型。
pub mod kind {
    use super::*;

    #[derive(Debug, Clone, Copy)]
    pub enum Date {}
    impl<'a> FieldKind<'a> for Date {
        type Value = u32;
        const NAME: &'static str = "DateRef";
        const PARSE: fn(&'a [u8]) -> Option<Self::Value> = parse_date;
    }

    #[derive(Debug, Clone, Copy)]
    pub enum Time {}
    impl<'a> FieldKind<'a> for Time {
        type Value = u32;
        const NAME: &'static str = "TimeRef";
        const PARSE: fn(&'a [u8]) -> Option<Self::Value> = parse_time_bytes;
    }

    #[derive(Debug, Clone, Copy)]
    pub enum Id {}
    impl<'a> FieldKind<'a> for Id {
        type Value = u64;
        const NAME: &'static str = "IdRef";
        const PARSE: fn(&'a [u8]) -> Option<Self::Value> = integer;
    }

    #[derive(Debug, Clone, Copy)]
    pub enum Price {}
    impl<'a> FieldKind<'a> for Price {
        type Value = i64;
        const NAME: &'static str = "PriceRef";
        const PARSE: fn(&'a [u8]) -> Option<Self::Value> = integer;
    }

    #[derive(Debug, Clone, Copy)]
    pub enum Qty {}
    impl<'a> FieldKind<'a> for Qty {
        type Value = i64;
        const NAME: &'static str = "QtyRef";
        const PARSE: fn(&'a [u8]) -> Option<Self::Value> = integer;
    }

    #[derive(Debug, Clone, Copy)]
    pub enum Amount {}
    impl<'a> FieldKind<'a> for Amount {
        type Value = i64;
        const NAME: &'static str = "AmountRef";
        const PARSE: fn(&'a [u8]) -> Option<Self::Value> = integer;
    }

    #[derive(Debug, Clone, Copy)]
    pub enum Count {}
    impl<'a> FieldKind<'a> for Count {
        type Value = u64;
        const NAME: &'static str = "CountRef";
        const PARSE: fn(&'a [u8]) -> Option<Self::Value> = integer;
    }

    #[derive(Debug, Clone, Copy)]
    pub enum Index {}
    impl<'a> FieldKind<'a> for Index {
        type Value = i64;
        const NAME: &'static str = "IndexRef";
        const PARSE: fn(&'a [u8]) -> Option<Self::Value> = integer;
    }

    #[derive(Debug, Clone, Copy)]
    pub enum Flag {}
    impl<'a> FieldKind<'a> for Flag {
        type Value = &'a str;
        const NAME: &'static str = "FlagRef";
        const PARSE: fn(&'a [u8]) -> Option<Self::Value> = flag;
    }
}

/// 八位自然日。`"20260105"` 转为 `20260105_u32`，仅检查八位数字，不检查日历。
pub type DateRef<'a> = FieldRef<'a, kind::Date>;

/// 时间按 `HHMMSSmmm` 编码。`"093001020"` 和 `"93001020"` 都转为 `93_001_020_u32`，
/// 表示 09:30:01.020。校验时、分、秒范围。可用 `format!("{time:09}")` 恢复九位显示。
pub type TimeRef<'a> = FieldRef<'a, kind::Time>;

/// 委托编号、成交编号或买卖序号。`"1053226"` 转为 `1_053_226_u64`，允许零。
pub type IdRef<'a> = FieldRef<'a, kind::Id>;

/// 原始价格整数。`"114300"` 转为 `114_300_i64`，不自动添加小数点。
pub type PriceRef<'a> = FieldRef<'a, kind::Price>;

/// 原始数量整数。`"-4291663196"` 转为 `-4_291_663_196_i64`，保留负值。
pub type QtyRef<'a> = FieldRef<'a, kind::Qty>;

/// 原始金额整数。`"5632691456"` 转为 `5_632_691_456_i64`，不按价量重新计算。
pub type AmountRef<'a> = FieldRef<'a, kind::Amount>;

/// 成交笔数或品种数。`"400"` 转为 `400_u64`，负数会返回错误。
pub type CountRef<'a> = FieldRef<'a, kind::Count>;

/// IOPV 或不加权指数的原始整数。`"0"` 转为 `0_i64`，不推断缩放倍数。
pub type IndexRef<'a> = FieldRef<'a, kind::Index>;

/// 按 UTF-8 借用标志文本。空串 `""`、空格 `" "`、零字节 `"\0"` 和数字字符 `"0"` 原样区分。
/// 不做 GBK 转码或买卖方向映射。遇到非 UTF-8 字节，可用 `.as_bytes()` 检查。
pub type FlagRef<'a> = FieldRef<'a, kind::Flag>;

impl IdRef<'_> {
    /// 沪市可选序号。空列及空白按未提供处理，其他非法内容仍报错。
    #[inline]
    pub fn or_zero(&self) -> R<u64> {
        if self.as_bytes().trim_ascii().is_empty() {
            Ok(0)
        } else {
            self.to_value()
        }
    }
}

/// 动态库只接收已切分的字段范围和已解析的代码。OnceCell 留在各自的 Rust 调用栈中。
/// N 是除去前两列代码后的字段数，字段顺序与日包一致，传递时无需再切 CSV。
#[repr(C)]
pub struct RowInput<'a, const N: usize> {
    symbol: Symbol,
    exchange_code: u32,
    fields: [BytesRef<'a>; N],
}

// 按固定列数切分字节区间，允许多一个尾逗号。
#[inline]
fn split_fields<const N: usize>(row: &[u8]) -> R<[BytesRef<'_>; N]> {
    let mut fields = [BytesRef::new(&[]); N];
    let mut rest = row.split(|&b| b == b',');
    for value in &mut fields {
        *value = BytesRef::new(rest.next().ok_or("L2 数据行列数不足")?);
    }
    // 有的月份在末尾多写一个逗号。
    if let Some(trailing) = rest.next()
        && (!trailing.is_empty() || rest.next().is_some())
    {
        return Err("L2 数据行列数过多".into());
    }
    Ok(fields)
}

/// `逐笔委托.csv` 的一条记录，共 10 列。委托编号与交易所委托号分别取值，委托类型和委托代码保留原文。
/// 下列示例使用 09:30:01.000 的逐笔委托，变量名为 `order`。
#[derive(Debug)]
pub struct OrderRow<'a> {
    /// 含市场的证券标识。直接取 `order.symbol` 得到 `symbol`，显示为 `000001.SZ`。
    pub symbol: Symbol,
    /// 源文件第二列的六位数字代码。`order.exchange_code` 为 `1_u32`，原文为 `000001`。
    pub exchange_code: u32,
    /// 自然日，格式为 `YYYYMMDD`。`*order.date` 得到 `20260105`（`u32`）。
    pub date: DateRef<'a>,
    /// 原文 `093001000` 表示 09:30:01.000。`*order.time` 得到 `93_001_000`（`u32`）。
    pub time: TimeRef<'a>,
    /// 文件中的委托编号，允许为零。`*order.order_seq` 得到 `0`（`u64`）。
    pub order_seq: IdRef<'a>,
    /// 交易所委托号，与委托编号分列保存。`*order.order_id` 得到 `1_053_226`（`u64`）。
    pub order_id: IdRef<'a>,
    /// 委托类型原文，样本中还出现过 `"A"`、`"D"`、`"S"`、`"1"`、`"U"`。`*order.order_type` 得到 `"0"`（`&str`）。
    pub order_type: FlagRef<'a>,
    /// 委托记录的代码标志。`*order.order_code` 得到 `"B"`（`&str`）。
    pub order_code: FlagRef<'a>,
    /// 委托价原值。`*order.order_price` 得到 `114_300`（`i64`）。
    pub order_price: PriceRef<'a>,
    /// 委托数量原值。`*order.order_qty` 得到 `600`（`i64`）。
    pub order_qty: QtyRef<'a>,
}

impl<'a> OrderRow<'a> {
    /// 标准 CSV 列序。流式读取器会核对表头，允许末尾多一个逗号。
    pub const HEADER: &'static str =
        "万得代码,交易所代码,自然日,时间,委托编号,交易所委托号,委托类型,委托代码,委托价格,委托数量";

    /// 解析不含换行符的委托行。列数和证券代码在这里检查，其他字段在取值时检查。
    ///
    /// ```
    /// # fn main() -> tick_api::R {
    /// use tick_api::rows::OrderRow;
    /// let order = OrderRow::parse(b"000001.SZ,000001,20260105,093001000,0,1053226,0,B,114300,600")?;
    /// let price: i64 = *order.order_price;
    /// let qty: i64 = *order.order_qty;
    /// assert_eq!((price, qty), (114_300, 600));
    /// assert_eq!(order.order_type.to_value()?, "0");
    /// # Ok(())
    /// # }
    /// ```
    /// 委托号与交易所订单号分别保留，委托数量和价格在使用时转换。
    #[inline]
    pub fn parse(row: &'a [u8]) -> R<Self> {
        let fields = split_fields::<10>(row)?;
        let (symbol, exchange_code) = parse_symbols(fields[0].as_bytes(), fields[1].as_bytes())?;
        // 本地回放与动态库使用相同的列序，不重复解析证券代码。
        Ok(Self::from_fields(
            symbol,
            exchange_code,
            fields[2..].try_into().unwrap(),
        ))
    }

    /// 把每列的原始借用关联到字段类型，数字和文本都等到实际使用时才解析。
    #[inline]
    fn from_fields(symbol: Symbol, exchange_code: u32, fields: &[BytesRef<'a>; 8]) -> Self {
        Self {
            symbol,
            exchange_code,
            date: DateRef::new(fields[0]),
            time: TimeRef::new(fields[1]),
            order_seq: IdRef::new(fields[2]),
            order_id: IdRef::new(fields[3]),
            order_type: FlagRef::new(fields[4]),
            order_code: FlagRef::new(fields[5]),
            order_price: PriceRef::new(fields[6]),
            order_qty: QtyRef::new(fields[7]),
        }
    }

    /// 只传原文指针和长度，缓存内容不会进入动态库接口。
    #[inline]
    pub fn input(&self) -> RowInput<'a, 8> {
        RowInput {
            symbol: self.symbol,
            exchange_code: self.exchange_code,
            fields: [
                self.date.raw,
                self.time.raw,
                self.order_seq.raw,
                self.order_id.raw,
                self.order_type.raw,
                self.order_code.raw,
                self.order_price.raw,
                self.order_qty.raw,
            ],
        }
    }

    /// 策略侧复用宿主已经切分好的列，建立本次回调的字段缓存。
    #[inline]
    pub(crate) fn from_input(input: &RowInput<'a, 8>) -> Self {
        Self::from_fields(input.symbol, input.exchange_code, &input.fields)
    }
}

/// `逐笔成交.csv` 的一条记录，共 12 列。成交文件也可能含撤单记录。不要只按行数统计实际成交笔数。
/// 下列示例使用 09:30:01.020 的逐笔成交，变量名为 `trade`。
#[derive(Debug)]
pub struct TradeRow<'a> {
    /// 含市场的证券标识。直接取 `trade.symbol` 得到 `symbol`，显示为 `000001.SZ`。
    pub symbol: Symbol,
    /// 源文件第二列的六位数字代码。`trade.exchange_code` 为 `1_u32`，原文为 `000001`。
    pub exchange_code: u32,
    /// 自然日，格式为 `YYYYMMDD`。`*trade.date` 得到 `20260105`（`u32`）。
    pub date: DateRef<'a>,
    /// 原文 `093001020` 表示 09:30:01.020。`*trade.time` 得到 `93_001_020`（`u32`）。
    pub time: TimeRef<'a>,
    /// 该条逐笔记录的成交编号。`*trade.trade_seq` 得到 `1_055_757`（`u64`）。
    pub trade_seq: IdRef<'a>,
    /// 成交记录的代码标志，也可能为 `"C"` 或空串。`*trade.trade_code` 得到 `"0"`（`&str`）。
    pub trade_code: FlagRef<'a>,
    /// 成交文件中的委托代码，独立于逐笔委托文件中的同名列。`*trade.order_code` 得到 `"0"`（`&str`）。
    pub order_code: FlagRef<'a>,
    /// 买卖标志原文。`*trade.bs_flag` 得到 `"S"`（`&str`）。
    pub bs_flag: FlagRef<'a>,
    /// 逐笔成交价原值。`*trade.trade_price` 得到 `114_300`（`i64`）。
    pub trade_price: PriceRef<'a>,
    /// 逐笔成交数量原值。`*trade.trade_qty` 得到 `7_900`（`i64`）。
    pub trade_qty: QtyRef<'a>,
    /// 该条记录关联的卖方序号，保留零值。`*trade.ask_id` 得到 `1_055_756`（`u64`）。
    pub ask_id: IdRef<'a>,
    /// 该条记录关联的买方序号，保留零值。`*trade.bid_id` 得到 `828_756`（`u64`）。
    pub bid_id: IdRef<'a>,
}

impl<'a> TradeRow<'a> {
    /// 沪市无成交编号且价量也不完整的占位记录。单独缺编号不影响有效成交。
    #[inline]
    pub fn is_sh_placeholder(&self) -> R<bool> {
        Ok(self.symbol.market == Market::SH
            && self.trade_seq.or_zero()? == 0
            && (matches!(self.trade_price.as_bytes().trim_ascii(), b"" | b"0")
                || matches!(self.trade_qty.as_bytes().trim_ascii(), b"" | b"0")))
    }

    /// 标准 CSV 列序。流式读取器会核对表头，允许末尾多一个逗号。
    pub const HEADER: &'static str = "万得代码,交易所代码,自然日,时间,成交编号,成交代码,委托代码,BS标志,成交价格,成交数量,叫卖序号,叫买序号";

    /// 解析不含换行符的成交行。相邻的两个逗号之间保留一个空字段。
    ///
    /// ```
    /// # fn main() -> tick_api::R {
    /// use tick_api::rows::TradeRow;
    /// let trade = TradeRow::parse(b"600000.SH,600000,20260105,093002640,581711,,,S,124600,500,477348,453859")?;
    /// assert_eq!(trade.trade_code.to_value()?, "");
    /// assert_eq!(trade.bs_flag.to_value()?, "S");
    /// assert_eq!(trade.time.as_bytes(), b"093002640");
    /// assert_eq!(trade.time.to_value()?, 93_002_640_u32);
    /// # Ok(())
    /// # }
    /// ```
    /// 区分成交编号、买卖双方母单号，方向标志保留原值。
    #[inline]
    pub fn parse(row: &'a [u8]) -> R<Self> {
        let fields = split_fields::<12>(row)?;
        let (symbol, exchange_code) = parse_symbols(fields[0].as_bytes(), fields[1].as_bytes())?;
        // 本地回放与动态库使用相同的列序，不重复解析证券代码。
        Ok(Self::from_fields(
            symbol,
            exchange_code,
            fields[2..].try_into().unwrap(),
        ))
    }

    /// 把每列的原始借用关联到字段类型，数字和文本都等到实际使用时才解析。
    #[inline]
    fn from_fields(symbol: Symbol, exchange_code: u32, fields: &[BytesRef<'a>; 10]) -> Self {
        Self {
            symbol,
            exchange_code,
            date: DateRef::new(fields[0]),
            time: TimeRef::new(fields[1]),
            trade_seq: IdRef::new(fields[2]),
            trade_code: FlagRef::new(fields[3]),
            order_code: FlagRef::new(fields[4]),
            bs_flag: FlagRef::new(fields[5]),
            trade_price: PriceRef::new(fields[6]),
            trade_qty: QtyRef::new(fields[7]),
            ask_id: IdRef::new(fields[8]),
            bid_id: IdRef::new(fields[9]),
        }
    }

    /// 只传原文指针和长度，缓存内容不会进入动态库接口。
    #[inline]
    pub fn input(&self) -> RowInput<'a, 10> {
        RowInput {
            symbol: self.symbol,
            exchange_code: self.exchange_code,
            fields: [
                self.date.raw,
                self.time.raw,
                self.trade_seq.raw,
                self.trade_code.raw,
                self.order_code.raw,
                self.bs_flag.raw,
                self.trade_price.raw,
                self.trade_qty.raw,
                self.ask_id.raw,
                self.bid_id.raw,
            ],
        }
    }

    /// 策略侧复用宿主已经切分好的列，建立本次回调的字段缓存。
    #[inline]
    pub(crate) fn from_input(input: &RowInput<'a, 10>) -> Self {
        Self::from_fields(input.symbol, input.exchange_code, &input.fields)
    }
}

/// `行情.csv` 的一条记录，共 66 列。四组盘口数组的下标 0 至 9 对应一至十档，同档价格和数量使用相同下标。
/// 下列示例使用 09:30:03.000 的行情快照，变量名为 `quote`。
#[derive(Debug)]
pub struct QuoteRow<'a> {
    /// 含市场的证券标识。直接取 `quote.symbol` 得到 `symbol`，显示为 `000001.SZ`。
    pub symbol: Symbol,
    /// 源文件第二列的六位数字代码。`quote.exchange_code` 为 `1_u32`，原文为 `000001`。
    pub exchange_code: u32,
    /// 自然日，格式为 `YYYYMMDD`。`*quote.date` 得到 `20260105`（`u32`）。
    pub date: DateRef<'a>,
    /// 原文 `093003000` 表示 09:30:03.000。`*quote.time` 得到 `93_003_000`（`u32`）。
    pub time: TimeRef<'a>,
    /// 快照记录的成交价。`*quote.price` 得到 `114_400`（`i64`）。
    pub price: PriceRef<'a>,
    /// 快照成交量，允许负值，另见 `total_volume`。`*quote.volume` 得到 `288_700`（`i64`）。
    pub volume: QtyRef<'a>,
    /// 快照成交额原值，另见 `total_amount`。`*quote.amount` 得到 `3_301_481`（`i64`）。
    pub amount: AmountRef<'a>,
    /// 快照记录的成交笔数。`*quote.trade_count` 得到 `400`（`u64`）。
    pub trade_count: CountRef<'a>,
    /// IOPV 指标的原始整数。`*quote.iopv` 得到 `0`（`i64`）。
    pub iopv: IndexRef<'a>,
    /// 快照成交标志原文，空串与 `"0"` 有别。`*quote.trade_flag` 得到 `""`（`&str`）。
    pub trade_flag: FlagRef<'a>,
    /// 快照买卖标志原文，此处为空串。`*quote.bs_flag` 得到 `""`（`&str`）。
    pub bs_flag: FlagRef<'a>,
    /// 截至该快照的当日累计成交量。`*quote.total_volume` 得到 `762_850`（`i64`）。
    pub total_volume: QtyRef<'a>,
    /// 截至该快照的当日累计成交额。`*quote.total_amount` 得到 `8_717_770`（`i64`）。
    pub total_amount: AmountRef<'a>,
    /// 截至该快照的当日最高价。`*quote.high_price` 得到 `114_500`（`i64`）。
    pub high_price: PriceRef<'a>,
    /// 截至该快照的当日最低价。`*quote.low_price` 得到 `114_200`（`i64`）。
    pub low_price: PriceRef<'a>,
    /// 当日开盘价。`*quote.open_price` 得到 `114_200`（`i64`）。
    pub open_price: PriceRef<'a>,
    /// 文件给出的前收盘价。`*quote.prev_close` 得到 `114_100`（`i64`）。
    pub prev_close: PriceRef<'a>,
    /// 卖盘各档申报价格（`i64`）。`*quote.ask_prices[0]` 得到 `114_400`，第十档 `[9]` 为 `115_300`。
    pub ask_prices: [PriceRef<'a>; 10],
    /// 卖盘各档申报数量（`i64`）。`*quote.ask_sizes[0]` 得到 `47_600`，第十档 `[9]` 为 `214_100`。
    pub ask_sizes: [QtyRef<'a>; 10],
    /// 买盘各档申报价格（`i64`）。`*quote.bid_prices[0]` 得到 `114_300`，第十档 `[9]` 为 `113_400`。
    pub bid_prices: [PriceRef<'a>; 10],
    /// 买盘各档申报数量（`i64`）。`*quote.bid_sizes[0]` 得到 `388_300`，第十档 `[9]` 为 `279_400`。
    pub bid_sizes: [QtyRef<'a>; 10],
    /// 快照给出的卖方加权平均价。`*quote.weighted_ask` 得到 `118_500`（`i64`）。
    pub weighted_ask: PriceRef<'a>,
    /// 快照给出的买方加权平均价。`*quote.weighted_bid` 得到 `112_900`（`i64`）。
    pub weighted_bid: PriceRef<'a>,
    /// 快照给出的卖方总量，直接取原列。`*quote.total_ask` 得到 `13_043_275`（`i64`）。
    pub total_ask: QtyRef<'a>,
    /// 快照给出的买方总量，直接取原列。`*quote.total_bid` 得到 `9_702_750`（`i64`）。
    pub total_bid: QtyRef<'a>,
    /// 不加权指数原值。`*quote.unweighted_index` 得到 `0`（`i64`）。
    pub unweighted_index: IndexRef<'a>,
    /// 快照中的品种总数。`*quote.instruments` 得到 `0`（`u64`）。
    pub instruments: CountRef<'a>,
    /// 快照中的上涨品种数。`*quote.rising` 得到 `0`（`u64`）。
    pub rising: CountRef<'a>,
    /// 快照中的下跌品种数。`*quote.falling` 得到 `0`（`u64`）。
    pub falling: CountRef<'a>,
    /// 快照中的持平品种数。`*quote.unchanged` 得到 `0`（`u64`）。
    pub unchanged: CountRef<'a>,
}

impl<'a> QuoteRow<'a> {
    /// 标准 CSV 列序。流式读取器会核对表头，允许末尾多一个逗号。
    pub const HEADER: &'static str = "万得代码,交易所代码,自然日,时间,成交价,成交量,成交额,成交笔数,IOPV,成交标志,BS标志,当日累计成交量,当日成交额,最高价,最低价,开盘价,前收盘,申卖价1,申卖价2,申卖价3,申卖价4,申卖价5,申卖价6,申卖价7,申卖价8,申卖价9,申卖价10,申卖量1,申卖量2,申卖量3,申卖量4,申卖量5,申卖量6,申卖量7,申卖量8,申卖量9,申卖量10,申买价1,申买价2,申买价3,申买价4,申买价5,申买价6,申买价7,申买价8,申买价9,申买价10,申买量1,申买量2,申买量3,申买量4,申买量5,申买量6,申买量7,申买量8,申买量9,申买量10,加权平均叫卖价,加权平均叫买价,叫卖总量,叫买总量,不加权指数,品种总数,上涨品种数,下跌品种数,持平品种数";

    /// 解析不含换行符的快照行。可只转换关注的档位，其他各档仍借用原行。
    ///
    /// ```
    /// use tick_api::{R, rows::QuoteRow};
    /// fn 买一价量(row: &[u8]) -> R<(i64, i64)> {
    ///     let quote = QuoteRow::parse(row)?;
    ///     Ok((*quote.bid_prices[0], *quote.bid_sizes[0]))
    /// }
    /// ```
    /// 四组十档字段按原文件的卖价、卖量、买价、买量顺序借用。
    #[inline]
    pub fn parse(row: &'a [u8]) -> R<Self> {
        let fields = split_fields::<66>(row)?;
        let (symbol, exchange_code) = parse_symbols(fields[0].as_bytes(), fields[1].as_bytes())?;
        // 本地回放与动态库使用相同的列序，不重复解析证券代码。
        Ok(Self::from_fields(
            symbol,
            exchange_code,
            fields[2..].try_into().unwrap(),
        ))
    }

    /// 把每列的原始借用关联到字段类型，数字和文本都等到实际使用时才解析。
    #[inline]
    fn from_fields(symbol: Symbol, exchange_code: u32, fields: &[BytesRef<'a>; 64]) -> Self {
        Self {
            symbol,
            exchange_code,
            date: DateRef::new(fields[0]),
            time: TimeRef::new(fields[1]),
            price: PriceRef::new(fields[2]),
            volume: QtyRef::new(fields[3]),
            amount: AmountRef::new(fields[4]),
            trade_count: CountRef::new(fields[5]),
            iopv: IndexRef::new(fields[6]),
            trade_flag: FlagRef::new(fields[7]),
            bs_flag: FlagRef::new(fields[8]),
            total_volume: QtyRef::new(fields[9]),
            total_amount: AmountRef::new(fields[10]),
            high_price: PriceRef::new(fields[11]),
            low_price: PriceRef::new(fields[12]),
            open_price: PriceRef::new(fields[13]),
            prev_close: PriceRef::new(fields[14]),
            ask_prices: std::array::from_fn(|level| PriceRef::new(fields[15 + level])),
            ask_sizes: std::array::from_fn(|level| QtyRef::new(fields[25 + level])),
            bid_prices: std::array::from_fn(|level| PriceRef::new(fields[35 + level])),
            bid_sizes: std::array::from_fn(|level| QtyRef::new(fields[45 + level])),
            weighted_ask: PriceRef::new(fields[55]),
            weighted_bid: PriceRef::new(fields[56]),
            total_ask: QtyRef::new(fields[57]),
            total_bid: QtyRef::new(fields[58]),
            unweighted_index: IndexRef::new(fields[59]),
            instruments: CountRef::new(fields[60]),
            rising: CountRef::new(fields[61]),
            falling: CountRef::new(fields[62]),
            unchanged: CountRef::new(fields[63]),
        }
    }

    /// 只传原文指针和长度，缓存内容不会进入动态库接口。
    #[inline]
    pub fn input(&self) -> RowInput<'a, 64> {
        let mut fields = [BytesRef::new(&[]); 64];
        fields[..15].copy_from_slice(&[
            self.date.raw,
            self.time.raw,
            self.price.raw,
            self.volume.raw,
            self.amount.raw,
            self.trade_count.raw,
            self.iopv.raw,
            self.trade_flag.raw,
            self.bs_flag.raw,
            self.total_volume.raw,
            self.total_amount.raw,
            self.high_price.raw,
            self.low_price.raw,
            self.open_price.raw,
            self.prev_close.raw,
        ]);
        // 前十五个字段之后依次是卖价、卖量、买价、买量，整组借用原始字节范围。
        fields[15..25].copy_from_slice(&self.ask_prices.each_ref().map(|v| v.raw));
        fields[25..35].copy_from_slice(&self.ask_sizes.each_ref().map(|v| v.raw));
        fields[35..45].copy_from_slice(&self.bid_prices.each_ref().map(|v| v.raw));
        fields[45..55].copy_from_slice(&self.bid_sizes.each_ref().map(|v| v.raw));
        fields[55..].copy_from_slice(&[
            self.weighted_ask.raw,
            self.weighted_bid.raw,
            self.total_ask.raw,
            self.total_bid.raw,
            self.unweighted_index.raw,
            self.instruments.raw,
            self.rising.raw,
            self.falling.raw,
            self.unchanged.raw,
        ]);
        RowInput {
            symbol: self.symbol,
            exchange_code: self.exchange_code,
            fields,
        }
    }

    /// 策略侧复用宿主已经切分好的列，建立本次回调的字段缓存。
    #[inline]
    pub(crate) fn from_input(input: &RowInput<'a, 64>) -> Self {
        Self::from_fields(input.symbol, input.exchange_code, &input.fields)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 原行、数值和错误独立缓存。首次读取一个字段不得顺带解析其他列。
    #[test]
    fn deref_parses_independent_fields_once() -> R {
        let raw = b"600000.SH,600000,20260105,093001000,0,00056,A,B,124600,bad";
        let order = OrderRow::parse(raw)?;
        assert_eq!(order.order_id.as_bytes(), b"00056");
        assert!(order.order_id.parsed.get().is_none());
        assert_eq!(*order.order_id, 56);
        let value = &*order.order_id;
        assert!(std::ptr::eq(value, &*order.order_id));
        assert!(order.order_price.parsed.get().is_none());
        assert!(order.order_qty.parsed.get().is_none());
        // 宽松读取的零值不会覆盖严格校验结果，反向调用顺序同样成立。
        assert_eq!(*order.order_qty, 0);
        assert!(order.order_qty.to_value().is_err());
        assert_eq!(order.order_seq.to_value()?, 0);
        assert_eq!(*order.order_seq, 0);
        let flag = FlagRef::new(BytesRef::new(&[0xff]));
        assert!(flag.to_value().is_err());
        assert_eq!(*flag, "");
        let time = TimeRef::new(BytesRef::new(b"246000000"));
        assert_eq!(*time, 0);
        assert!(time.to_value().is_err());
        assert_eq!(*DateRef::new(BytesRef::new(b"")), 0);
        assert_eq!(*IdRef::new(BytesRef::new(b"18446744073709551616")), 0);
        assert_eq!(*AmountRef::new(BytesRef::new(b"9223372036854775808")), 0);
        assert_eq!(*QtyRef::new(BytesRef::new(b"-200")), -200);
        Ok(())
    }

    /// 跨库传递只借用各列原文字节，十档和全部其他字段必须与原 CSV 顺序一致。
    #[test]
    fn wire_fields_preserve_all_columns() -> R {
        // 逐列核对字节地址和长度，确认传入时没有复制或重排字段。
        fn check<const N: usize>(raw: &[u8], input: &RowInput<'_, N>) {
            let fields: Vec<_> = raw.split(|v| *v == b',').skip(2).collect();
            assert_eq!(fields.len(), N);
            for (wire, expected) in input.fields.iter().zip(fields) {
                assert!(std::ptr::eq(wire.as_bytes(), expected));
            }
        }
        let order = b"600000.SH,600000,20260105,093001000,0,00056,A,B,124600,100";
        check(order, &OrderRow::parse(order)?.input());
        let trade = b"000001.SZ,000001,20260105,093001010,99,0,0,B,114300,100,1,3";
        check(trade, &TradeRow::parse(trade)?.input());
        let values = (2..66).map(|v| v.to_string()).collect::<Vec<_>>().join(",");
        let quote = format!("000001.SZ,000001,{values}");
        let row = QuoteRow::parse(quote.as_bytes())?;
        let input = row.input();
        check(quote.as_bytes(), &input);
        let restored = QuoteRow::from_input(&input);
        assert_eq!(*restored.bid_prices[0], 37);
        assert_eq!(*restored.ask_sizes[9], 36);
        assert_eq!(*restored.unchanged, 65);
        assert!(restored.bid_sizes[0].parsed.get().is_none());
        Ok(())
    }

    // 验证代码带市场可脱离原行并恢复前导零。
    #[test]
    fn symbol_owned_and_padded() -> R {
        let code = {
            let row = b"000001.SZ,000001,20260630,91500020,1387,C,0,,0,100,0,1386,".to_vec();
            let trade = TradeRow::parse(&row)?;
            assert_eq!(trade.exchange_code, 1);
            trade.symbol
        };
        assert_eq!(code.market, Market::SZ);
        assert_eq!(code.code, 1);
        assert_eq!(code.to_string(), "000001.SZ");
        assert_ne!(code, Symbol::parse(b"000001.SH")?);
        for invalid_code in ["", "00001.SZ", "0000X1.SH", "000001", "000001.XY"] {
            assert!(Symbol::parse(invalid_code.as_bytes()).is_err());
        }
        Ok(())
    }

    // 验证委托字段借用原行按需转换。
    #[test]
    fn order_borrows_fields() -> R {
        let raw = b"600000.SH,600000,20260105,091500000,0,74,A,B,103800,100";
        let order = OrderRow::parse(raw)?;
        assert_eq!(order.symbol.market, Market::SH);
        assert_eq!(
            order.order_qty.as_bytes().as_ptr(),
            raw[raw.len() - 3..].as_ptr()
        );
        assert_eq!(order.date.to_value()?, 20260105);
        assert_eq!(order.time.to_value()?, 91_500_000);
        assert_eq!(order.time.as_bytes(), b"091500000");
        assert_eq!(order.order_id.to_value()?, 74);
        assert_eq!(order.order_type.to_value()?, "A");
        assert_eq!(
            order.order_price.to_value()? * order.order_qty.to_value()?,
            10_380_000
        );
        assert!(OrderRow::parse(b"a,b,c").is_err());
        assert!(OrderRow::parse(b"600000.SH,600000,c,d,e,f,g,h,i,j,k").is_err());
        Ok(())
    }

    // 验证沪深成交标志不归一化。
    #[test]
    fn flags_preserved() -> R {
        let trade =
            TradeRow::parse(b"000001.SZ,000001,20260630,91500020,1387,\0, ,,0,100,0,1386,")?;
        assert_eq!(trade.trade_code.to_value()?, "\0");
        assert_eq!(trade.order_code.to_value()?, " ");
        assert_eq!(trade.bs_flag.to_value()?, "");
        assert_eq!(trade.ask_id.to_value()?, 0);
        assert_eq!(trade.bid_id.to_value()?, 1386);
        assert_eq!(trade.time.to_value()?, 91_500_020);
        Ok(())
    }

    // 验证快照十档列位置及负数。
    #[test]
    fn quote_depth_and_negatives() -> R {
        let mut fields = (0..66).map(|i| i.to_string()).collect::<Vec<_>>();
        fields[0] = "588000.SZ".into();
        fields[1] = "588000".into();
        fields[5] = "-4291663196".into();
        fields[12] = "5632691456".into();
        let raw = fields.join(",");
        let quote = QuoteRow::parse(raw.as_bytes())?;
        assert_eq!(quote.volume.to_value()?, -4_291_663_196);
        assert_eq!(quote.total_amount.to_value()?, 5_632_691_456);
        assert_eq!(quote.ask_prices[0].to_value()?, 17);
        assert_eq!(quote.ask_sizes[9].to_value()?, 36);
        assert_eq!(quote.bid_prices[0].to_value()?, 37);
        assert_eq!(quote.bid_sizes[9].to_value()?, 56);
        assert_eq!(quote.unchanged.to_value()?, 65);
        Ok(())
    }

    // 验证未用列不提前转换且错误值不默认为零。
    #[test]
    fn lazy_parse_errors() -> R {
        let order = OrderRow::parse(
            b"600000.SH,600000,20260105,096000000,0,18446744073709551615,A,B,bad,",
        )?;
        assert_eq!(order.order_id.to_value()?, u64::MAX);
        assert_eq!(order.order_price.as_bytes(), b"bad");
        assert!(order.order_price.to_value().is_err());
        assert!(order.order_qty.to_value().is_err());
        assert!(order.time.to_value().is_err());
        assert!(
            IdRef::new(BytesRef::new(b"18446744073709551616"))
                .to_value()
                .is_err()
        );
        assert!(
            AmountRef::new(BytesRef::new(b"9223372036854775808"))
                .to_value()
                .is_err()
        );
        assert_eq!(
            QtyRef::new(BytesRef::new(b"-9223372036854775808")).to_value()?,
            i64::MIN
        );
        Ok(())
    }
}
