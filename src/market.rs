//! 逐笔撤销和合成盘口。价格原值为万分之一元，数量为股。
use crate::行数据::*;

#[repr(C)]
#[derive(Debug)]
pub struct 逐笔撤单<'a> {
    pub 万得代码: 股票代码,
    pub 时间: 时间引用<'a>,
    /// 沪市委托编号 / 深市撤单事件的成交编号。
    pub 撤单编号: 编号引用<'a>,
    pub 交易所委托号: 编号引用<'a>,
    /// ASCII B 或 S。
    pub 方向: u8,
    /// 深市保留 C 行的原始价格（一般为零），不猜测原委托价。
    pub 价格: 价格引用<'a>,
    pub 数量: 数量引用<'a>,
}

impl<'a> 逐笔撤单<'a> {
    pub fn 沪市(row: &逐笔委托<'a>) -> Option<Self> {
        if row.万得代码.市场 != 市场::SH || row.委托类型.as_bytes() != b"D" {
            return None;
        }
        Some(Self {
            万得代码: row.万得代码,
            时间: row.时间,
            撤单编号: row.委托编号,
            交易所委托号: row.交易所委托号,
            价格: row.委托价格,
            数量: row.委托数量,
            方向: match row.委托代码.as_bytes() {
                b"B" => b'B',
                b"S" => b'S',
                _ => return None,
            },
        })
    }

    pub fn 深市(row: &逐笔成交<'a>) -> Option<Self> {
        if row.万得代码.市场 != 市场::SZ || row.成交代码.as_bytes() != b"C" {
            return None;
        }
        let nonzero = |id: 编号引用<'_>| id.as_bytes().iter().any(|b| matches!(b, b'1'..=b'9'));
        let (方向, 单号) = match (nonzero(row.叫买序号), nonzero(row.叫卖序号)) {
            (true, false) => (b'B', row.叫买序号),
            (false, true) => (b'S', row.叫卖序号),
            _ => return None,
        };
        Some(Self {
            万得代码: row.万得代码,
            时间: row.时间,
            撤单编号: row.成交编号,
            交易所委托号: 单号,
            价格: row.成交价格,
            数量: row.成交数量,
            方向,
        })
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct 档位 {
    pub 价格: i64,
    pub 数量: i64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum 阶段 {
    盘前,
    开盘竞价,
    早盘,
    午休,
    午后,
    收盘竞价,
    收盘,
    临停,
}

/// 报价变化时推送。未成交价及空档为零，竞价买卖一档为虚拟价量。
#[repr(C)]
#[derive(Debug, PartialEq, Eq)]
pub struct 实时盘口 {
    pub 股票代码: 股票代码,
    pub 交易阶段: 阶段,
    pub 前收盘价: i64,
    pub 开盘价: i64,
    pub 最高价: i64,
    pub 最低价: i64,
    pub 最新价: i64,
    pub 收盘价: i64,
    pub 累计成交量: i64,
    /// 金额以 128 位整数精确保留，低位在前。
    pub 成交额分段: [u64; 2],
    pub 买盘: [档位; 10],
    pub 卖盘: [档位; 10],
}

impl 实时盘口 {
    pub fn 累计成交额(&self) -> i128 {
        (i128::from(self.成交额分段[1]) << 64) | i128::from(self.成交额分段[0])
    }

    pub fn 竞价参考价(&self) -> Option<i64> {
        matches!(self.交易阶段, 阶段::开盘竞价 | 阶段::收盘竞价).then_some(self.买盘[0].价格)
    }
}
