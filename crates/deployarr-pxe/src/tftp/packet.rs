//! The TFTP packets, and the options that a request negotiates.

const RRQ: u16 = 1;
const WRQ: u16 = 2;
const DATA: u16 = 3;
const ACK: u16 = 4;
const ERROR: u16 = 5;
const OACK: u16 = 6;

/// The length of a DATA packet's opcode and block number.
pub(super) const DATA_HEADER: usize = 4;

const DEFAULT_BLKSIZE: usize = 512;
/// RFC 2348 allows no smaller value.
const MIN_BLKSIZE: usize = 8;
const MAX_BLKSIZE: usize = 32768;
const MAX_WINDOWSIZE: usize = 32;

/// The error codes that the server sends (RFC 1350 and RFC 2347).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ErrorCode {
    NotDefined = 0,
    FileNotFound = 1,
    AccessViolation = 2,
    IllegalOperation = 4,
    OptionNegotiation = 8,
}

/// An ERROR packet that the server answers with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Refusal {
    code: ErrorCode,
    message: &'static str,
}

impl Refusal {
    pub(super) fn new(code: ErrorCode, message: &'static str) -> Self {
        Self { code, message }
    }

    pub(super) fn encode(self) -> Vec<u8> {
        let mut out = header(ERROR, self.code as u16);
        out.extend(self.message.as_bytes());
        out.push(0);
        out
    }
}

/// A read request.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Request {
    pub(super) path: String,
    /// The option names and values, as sent.
    pub(super) options: Vec<(String, String)>,
}

impl Request {
    /// Parses a datagram that arrived at the listening port. An ERROR gives
    /// `None`, because no ERROR gets an answer.
    ///
    /// The server sends each file as it is, whatever transfer mode the
    /// request names.
    pub(super) fn parse(datagram: &[u8]) -> Result<Option<Self>, Refusal> {
        let illegal = Refusal::new(ErrorCode::IllegalOperation, "Illegal TFTP operation");
        let (opcode, fields) = datagram.split_first_chunk().ok_or(illegal)?;
        match u16::from_be_bytes(*opcode) {
            RRQ => {}
            WRQ => {
                return Err(Refusal::new(
                    ErrorCode::AccessViolation,
                    "The server is read-only",
                ));
            }
            ERROR => return Ok(None),
            _ => return Err(illegal),
        }
        let fields = fields.strip_suffix(&[0]).ok_or(illegal)?;
        let mut fields = fields
            .split(|byte| *byte == 0)
            .map(|field| String::from_utf8_lossy(field).into_owned());
        let (Some(path), Some(_mode)) = (fields.next(), fields.next()) else {
            return Err(illegal);
        };
        let mut options = Vec::new();
        while let Some(name) = fields.next() {
            let value = fields.next().ok_or(illegal)?;
            options.push((name, value));
        }
        Ok(Some(Self { path, options }))
    }
}

/// The sizes of a transfer.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Negotiated {
    pub(super) blksize: usize,
    pub(super) windowsize: usize,
    /// The request asked for `tsize`.
    pub(super) tsize: bool,
    /// The packet that grants the request's options, when it names one that
    /// the server knows.
    pub(super) oack: Option<Vec<u8>>,
}

/// Clamps each option to its limit and grants it. The OACK holds the options
/// in the order and the letter case of the request. It leaves out an option
/// that the server does not know, and a repeat of one.
pub(super) fn negotiate(
    options: &[(String, String)],
    file_size: u64,
) -> Result<Negotiated, Refusal> {
    let mut blksize = None;
    let mut windowsize = None;
    let mut tsize = None;
    let mut oack = OACK.to_be_bytes().to_vec();
    for (name, value) in options {
        let granted = match name.to_ascii_lowercase().as_str() {
            "blksize" if blksize.is_none() => {
                let granted = clamp(value, MIN_BLKSIZE, MAX_BLKSIZE, "Unacceptable blksize")?;
                blksize = Some(granted);
                granted.to_string()
            }
            "windowsize" if windowsize.is_none() => {
                let granted = clamp(value, 1, MAX_WINDOWSIZE, "Unacceptable windowsize")?;
                windowsize = Some(granted);
                granted.to_string()
            }
            "tsize" if tsize.is_none() => {
                tsize = Some(file_size);
                file_size.to_string()
            }
            _ => continue,
        };
        oack.extend(format!("{name}\0{granted}\0").as_bytes());
    }
    let any_granted = blksize.is_some() || windowsize.is_some() || tsize.is_some();
    Ok(Negotiated {
        blksize: blksize.unwrap_or(DEFAULT_BLKSIZE),
        windowsize: windowsize.unwrap_or(1),
        tsize: tsize.is_some(),
        oack: any_granted.then_some(oack),
    })
}

/// Lowers `value` to `max`, and refuses a value below `min` or one that is
/// not a decimal number.
fn clamp(value: &str, min: usize, max: usize, message: &'static str) -> Result<usize, Refusal> {
    let refusal = Refusal::new(ErrorCode::OptionNegotiation, message);
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(refusal);
    }
    // Only a number that is too large fails to parse here.
    let number = value.parse().unwrap_or(usize::MAX);
    if number < min {
        return Err(refusal);
    }
    Ok(number.min(max))
}

/// A DATA packet with room for `len` bytes, which the caller fills.
pub(super) fn data(block: u16, len: usize) -> Vec<u8> {
    let mut out = header(DATA, block);
    out.resize(DATA_HEADER + len, 0);
    out
}

fn header(opcode: u16, second: u16) -> Vec<u8> {
    [opcode.to_be_bytes(), second.to_be_bytes()].concat()
}

/// A packet that the client sends during a transfer.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Answer {
    Ack(u16),
    Error,
}

impl Answer {
    /// Any other packet gives `None`.
    pub(super) fn parse(datagram: &[u8]) -> Option<Self> {
        let (opcode, rest) = datagram.split_first_chunk()?;
        match u16::from_be_bytes(*opcode) {
            ACK => rest
                .first_chunk()
                .map(|block| Self::Ack(u16::from_be_bytes(*block))),
            ERROR => Some(Self::Error),
            _ => None,
        }
    }
}
