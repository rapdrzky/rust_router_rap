use chrono::{NaiveDateTime, TimeDelta, Utc};
const WIB_OFFSET_HOURS: i64 = 7;
pub fn now_wib() -> String {
    (Utc::now().naive_utc() + TimeDelta::hours(WIB_OFFSET_HOURS))
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}
pub fn now_epoch_ms() -> i64 {
    Utc::now().timestamp_millis()
}
pub fn wib_passed(stored: NaiveDateTime) -> bool {
    stored <= Utc::now().naive_utc() + TimeDelta::hours(WIB_OFFSET_HOURS)
}
pub const WIB_NOW: &str = "'now', '+7 hours'";
pub fn wib_today_clause(column: &str) -> String {
    format!("{column} >= datetime({WIB_NOW}, 'start of day')")
}
pub fn wib_today() -> String {
    (Utc::now().naive_utc() + TimeDelta::hours(WIB_OFFSET_HOURS))
        .format("%Y-%m-%d")
        .to_string()
}
