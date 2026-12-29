-- Core algebraic value types: Option<`T>, Result<`T, `E>, and Pair<`A, `B>.

enum Option<`T>
    None
    Some(`T)

impl Option<`T>
    fun is_some (self) -> u1
        match self
            .Some _ => return 1'b1
            .None => return 1'b0

    fun is_none (self) -> u1
        return !self.is_some()

    fun unwrap_or (self, fallback: `T) -> `T
        match self
            .Some v => return v
            .None => return fallback

enum Result<`T, `E>
    Ok(`T)
    Err(`E)

impl Result<`T, `E>
    fun is_ok (self) -> u1
        match self
            .Ok _ => return 1'b1
            .Err _ => return 1'b0

    fun is_err (self) -> u1
        return !self.is_ok()

    fun unwrap_or (self, fallback: `T) -> `T
        match self
            .Ok v => return v
            .Err _ => return fallback

struct Pair<`A, `B>
    first: `A
    second: `B
