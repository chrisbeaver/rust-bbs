pub const CLEAR: &str = "\x1b[2J\x1b[H";
pub const RESET: &str = "\x1b[0m";
pub const BOLD: &str = "\x1b[1m";
pub const CYAN: &str = "\x1b[36m";
pub const GREEN: &str = "\x1b[32m";
pub const YELLOW: &str = "\x1b[33m";
pub const RED: &str = "\x1b[31m";

pub fn banner() -> String {
    format!(
        "{CLEAR}{CYAN}{BOLD}\r\n\
         *************************************\r\n\
         *             R U S T - B B S       *\r\n\
         *      a retro SSH bulletin board   *\r\n\
         *************************************\r\n\
         {RESET}\r\n"
    )
}
