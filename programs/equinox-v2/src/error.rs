use pinocchio::error::ProgramError;

/// Custom program errors. Codes are stable: clients match on them.
#[repr(u32)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    InvalidInstruction = 0x7000,
    InvalidAccount = 0x7001,
    Unauthorized = 0x7002,
    Paused = 0x7003,
    ArithmeticOverflow = 0x7004,
    AlreadyInitialized = 0x7005,
    TooManyMarkets = 0x7006,
    TooManyPositions = 0x7007,
    MarketHalted = 0x7008,
    ReduceOnly = 0x7009,
    StalePrice = 0x700A,
    PriceMoveTooLarge = 0x700B,
    ConfidenceTooWide = 0x700C,
    InvalidPrice = 0x700D,
    BookNotReady = 0x700E,
    BookFull = 0x700F,
    BookCorrupt = 0x7010,
    RingFull = 0x7011,
    EventsPending = 0x7012,
    PostOnlyWouldCross = 0x7013,
    SelfTrade = 0x7014,
    OrderNotFound = 0x7015,
    InsufficientMargin = 0x7016,
    OpenInterestCap = 0x7017,
    CheckpointInProgress = 0x7018,
    CheckpointNotInProgress = 0x7019,
    CheckpointIncomplete = 0x701A,
    CheckpointAhead = 0x701B,
    NothingToCheckpoint = 0x701C,
    InsufficientCollateral = 0x701D,
    MagicBlockInvalidAccount = 0x701E,
    NotImplemented = 0x701F,
    RedeemLocked = 0x7020,
    LpLimit = 0x7021,
    NotLiquidatable = 0x7022,
    NoLiquidity = 0x7023,
    AccountNotEmpty = 0x7024,
    MarketNotClosable = 0x7025,
}

impl From<Error> for ProgramError {
    fn from(error: Error) -> Self {
        ProgramError::Custom(error as u32)
    }
}
