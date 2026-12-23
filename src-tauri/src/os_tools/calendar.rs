use super::shortcuts::{MacOsShortcutsAdapter, ShortcutsAdapter};
use super::{run_osascript, wait_slot_timeout, AsyncResultSlot, OsToolError};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarEventInfo {
    pub id: String,
    pub title: String,
    pub calendar: String,
    pub start_epoch: i64,
    pub end_epoch: i64,
    pub location: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EventQuery {
    pub when: Option<String>,
    pub start: Option<String>,
    pub end: Option<String>,
    pub calendar_name: Option<String>,
    pub query: Option<String>,
    pub limit: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateEventInput {
    pub title: String,
    pub start: Option<String>,
    pub end: Option<String>,
    pub when: Option<String>,
    pub calendar_name: Option<String>,
    pub location: Option<String>,
    pub notes: Option<String>,
    pub attendees: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReminderInfo {
    pub id: String,
    pub title: String,
    pub list_name: String,
    pub completed: bool,
    pub due_epoch: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateReminderInput {
    pub title: String,
    pub when: Option<String>,
    pub list_name: Option<String>,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteSummary {
    pub title: String,
    pub folder: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteContent {
    pub title: String,
    pub folder: String,
    pub body: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClockOp {
    SetTimer,
    PauseTimer,
    ResumeTimer,
    CancelTimer,
    CreateAlarm,
    UpdateAlarm,
    DeleteAlarm,
    SnoozeAlarm,
    DismissAlarm,
    StartStopwatch,
    StopStopwatch,
    LapStopwatch,
    ResetStopwatch,
}

impl ClockOp {
    pub fn parse(op: &str) -> Option<Self> {
        match op.trim().to_lowercase().as_str() {
            "set_timer" | "start_timer" => Some(Self::SetTimer),
            "pause_timer" => Some(Self::PauseTimer),
            "resume_timer" => Some(Self::ResumeTimer),
            "cancel_timer" | "cancel_timers" | "stop_timer" => Some(Self::CancelTimer),
            "create_alarm" | "add_alarm" | "set_alarm" => Some(Self::CreateAlarm),
            "update_alarm" | "toggle_alarm" => Some(Self::UpdateAlarm),
            "delete_alarm" | "delete_alarms" | "remove_alarm" => Some(Self::DeleteAlarm),
            "snooze_alarm" => Some(Self::SnoozeAlarm),
            "dismiss_alarm" => Some(Self::DismissAlarm),
            "start_stopwatch" => Some(Self::StartStopwatch),
            "stop_stopwatch" => Some(Self::StopStopwatch),
            "lap_stopwatch" => Some(Self::LapStopwatch),
            "reset_stopwatch" => Some(Self::ResetStopwatch),
            _ => None,
        }
    }

    pub fn shortcut_and_verb(self) -> (&'static str, &'static str) {
        match self {
            Self::SetTimer => ("ULTRON Timer", "set"),
            Self::PauseTimer => ("ULTRON Timer", "pause"),
            Self::ResumeTimer => ("ULTRON Timer", "resume"),
            Self::CancelTimer => ("ULTRON Timer", "cancel"),
            Self::CreateAlarm => ("ULTRON Alarm", "create"),
            Self::UpdateAlarm => ("ULTRON Alarm", "update"),
            Self::DeleteAlarm => ("ULTRON Alarm", "delete"),
            Self::SnoozeAlarm => ("ULTRON Alarm", "snooze"),
            Self::DismissAlarm => ("ULTRON Alarm", "dismiss"),
            Self::StartStopwatch => ("ULTRON Stopwatch", "start"),
            Self::StopStopwatch => ("ULTRON Stopwatch", "stop"),
            Self::LapStopwatch => ("ULTRON Stopwatch", "lap"),
            Self::ResetStopwatch => ("ULTRON Stopwatch", "reset"),
        }
    }

    pub fn requires_value(self) -> bool {
        matches!(self, Self::SetTimer | Self::CreateAlarm)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClockOutcome {
    pub target: String,
    pub opened_clock_only: bool,
}

pub trait CalendarNotesAdapter: Send + Sync {
    fn list_calendars(&self) -> Result<Vec<String>, OsToolError>;
    fn list_events(&self, range: &EventQuery) -> Result<Vec<CalendarEventInfo>, OsToolError>;
    fn create_event(&self, input: &CreateEventInput) -> Result<CalendarEventInfo, OsToolError>;
    fn delete_event(&self, title_or_id: &str, when: Option<&str>) -> Result<String, OsToolError>;
    fn list_reminders(
        &self,
        list_name: Option<&str>,
        include_completed: bool,
    ) -> Result<Vec<ReminderInfo>, OsToolError>;
    fn create_reminder(&self, input: &CreateReminderInput) -> Result<ReminderInfo, OsToolError>;
    fn complete_reminder(
        &self,
        title_or_id: &str,
        list_name: Option<&str>,
    ) -> Result<String, OsToolError>;
    fn delete_reminder(
        &self,
        title_or_id: &str,
        list_name: Option<&str>,
    ) -> Result<String, OsToolError>;
    fn open_calendar_view(&self, view: &str, date: Option<&str>) -> Result<String, OsToolError>;
    fn list_notes(&self, folder: Option<&str>, limit: usize) -> Result<Vec<NoteSummary>, OsToolError>;
    fn search_notes(&self, query: &str, limit: usize) -> Result<Vec<NoteSummary>, OsToolError>;
    fn get_note(&self, title: &str, folder: Option<&str>) -> Result<NoteContent, OsToolError>;
    fn create_note(
        &self,
        title: &str,
        body: &str,
        folder: Option<&str>,
    ) -> Result<String, OsToolError>;
    fn append_note(
        &self,
        title: &str,
        text: &str,
        folder: Option<&str>,
    ) -> Result<String, OsToolError>;
    fn delete_note(&self, title: &str, folder: Option<&str>) -> Result<String, OsToolError>;
    fn set_timer_or_alarm(
        &self,
        op: ClockOp,
        label: Option<&str>,
        when_or_seconds: &str,
    ) -> Result<ClockOutcome, OsToolError>;
    fn execute_clock_op(
        &self,
        op: ClockOp,
        label: Option<&str>,
        when_or_seconds: Option<&str>,
        _ar: bool,
    ) -> Result<ClockOutcome, OsToolError> {
        self.set_timer_or_alarm(op, label, when_or_seconds.unwrap_or(""))
    }
}

fn escape_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
            if leap { 29 } else { 28 }
        }
        _ => 0,
    }
}

fn local_tz_offset_secs(epoch_guess: i64) -> i64 {
    #[cfg(target_os = "macos")]
    {
        let tz = objc2_foundation::NSTimeZone::localTimeZone();
        let dt = objc2_foundation::NSDate::dateWithTimeIntervalSince1970(epoch_guess as f64);
        tz.secondsFromGMTForDate(&dt) as i64
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = epoch_guess;
        0
    }
}

fn parse_tz_suffix<'a>(raw: &'a str, full: &str) -> Result<(&'a str, Option<i64>), OsToolError> {
    if let Some(prefix) = raw.strip_suffix('Z').or_else(|| raw.strip_suffix('z')) {
        return Ok((prefix, Some(0)));
    }
    if let Some(pos) = raw.rfind(['+', '-']) {
        // Guard against matching negative years before 'T'
        let tz_part = &raw[pos..];
        let sign = if tz_part.starts_with('-') { -1 } else { 1 };
        let digits = &tz_part[1..];
        let (h, m) = if let Some((hs, ms)) = digits.split_once(':') {
            (hs, ms)
        } else if digits.len() == 4 {
            (&digits[..2], &digits[2..])
        } else if digits.len() == 2 {
            (digits, "0")
        } else {
            return Err(OsToolError::InvalidInput(format!(
                "invalid timezone offset in '{full}'"
            )));
        };
        let hours: i64 = h
            .parse()
            .map_err(|_| OsToolError::InvalidInput(format!("invalid timezone offset in '{full}'")))?;
        let mins: i64 = m
            .parse()
            .map_err(|_| OsToolError::InvalidInput(format!("invalid timezone offset in '{full}'")))?;
        if hours > 23 || mins > 59 {
            return Err(OsToolError::InvalidInput(format!(
                "out-of-range timezone offset in '{full}'"
            )));
        }
        return Ok((&raw[..pos], Some(sign * (hours * 3600 + mins * 60))));
    }
    Ok((raw, None))
}

fn parse_date_impl(
    raw: &str,
    now_epoch: i64,
    default_hour: i64,
    use_local_tz_for_naive: bool,
) -> Result<i64, OsToolError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(OsToolError::InvalidInput("date/time string cannot be empty".to_string()));
    }
    let lower = trimmed.to_lowercase();
    if lower == "now" {
        return Ok(now_epoch);
    }
    if lower == "today" || lower == "tomorrow" {
        let tz_off = if use_local_tz_for_naive {
            local_tz_offset_secs(now_epoch)
        } else {
            0
        };
        let local_day = (now_epoch + tz_off).div_euclid(86_400)
            + if lower == "tomorrow" { 1 } else { 0 };
        return Ok(local_day * 86_400 + default_hour * 3600 - tz_off);
    }
    if let Some(rest) = lower.strip_prefix('+') {
        if let Some(num) = rest.strip_suffix('h') {
            let hours: i64 = num.trim().parse().map_err(|_| {
                OsToolError::InvalidInput(format!("invalid relative hours '{trimmed}'"))
            })?;
            return Ok(now_epoch + hours * 3600);
        }
        if let Some(num) = rest.strip_suffix('m') {
            let mins: i64 = num.trim().parse().map_err(|_| {
                OsToolError::InvalidInput(format!("invalid relative minutes '{trimmed}'"))
            })?;
            return Ok(now_epoch + mins * 60);
        }
        if let Some(num) = rest.strip_suffix('d') {
            let days: i64 = num.trim().parse().map_err(|_| {
                OsToolError::InvalidInput(format!("invalid relative days '{trimmed}'"))
            })?;
            return Ok(now_epoch + days * 86_400);
        }
    }

    let (date_part, time_and_tz) = if let Some((d, t)) = trimmed.split_once(['T', ' ']) {
        (d, Some(t))
    } else {
        (trimmed, None)
    };

    let d_parts: Vec<&str> = date_part.split('-').collect();
    if d_parts.len() != 3 {
        return Err(OsToolError::InvalidInput(format!(
            "unsupported date format '{trimmed}' (expected YYYY-MM-DD or YYYY-MM-DDTHH:MM:SS)"
        )));
    }
    let year: i64 = d_parts[0]
        .parse()
        .map_err(|_| OsToolError::InvalidInput(format!("invalid year in '{trimmed}'")))?;
    let month: i64 = d_parts[1]
        .parse()
        .map_err(|_| OsToolError::InvalidInput(format!("invalid month in '{trimmed}'")))?;
    let day: i64 = d_parts[2]
        .parse()
        .map_err(|_| OsToolError::InvalidInput(format!("invalid day in '{trimmed}'")))?;
    let max_day = days_in_month(year, month);
    if !(1..=12).contains(&month) || !(1..=max_day).contains(&day) {
        return Err(OsToolError::InvalidInput(format!("out-of-range date in '{trimmed}'")));
    }

    let (hour, minute, second, explicit_offset) = if let Some(tp_raw) = time_and_tz {
        let (base, offset) = parse_tz_suffix(tp_raw, trimmed)?;
        let t_parts: Vec<&str> = base.split(':').collect();
        if t_parts.len() < 2 || t_parts.len() > 3 {
            return Err(OsToolError::InvalidInput(format!("invalid time in '{trimmed}'")));
        }
        let h: i64 = t_parts[0]
            .parse()
            .map_err(|_| OsToolError::InvalidInput(format!("invalid hour in '{trimmed}'")))?;
        let m: i64 = t_parts[1]
            .parse()
            .map_err(|_| OsToolError::InvalidInput(format!("invalid minute in '{trimmed}'")))?;
        let s: i64 = t_parts
            .get(2)
            .map(|v| v.parse())
            .transpose()
            .map_err(|_| OsToolError::InvalidInput(format!("invalid second in '{trimmed}'")))?
            .unwrap_or(0);
        if !(0..=23).contains(&h) || !(0..=59).contains(&m) || !(0..=59).contains(&s) {
            return Err(OsToolError::InvalidInput(format!("out-of-range time in '{trimmed}'")));
        }
        (h, m, s, offset)
    } else {
        (default_hour, 0, 0, None)
    };

    let days = days_from_civil(year, month, day);
    let wall_epoch = days * 86_400 + hour * 3600 + minute * 60 + second;
    let offset = match explicit_offset {
        Some(off) => off,
        None if use_local_tz_for_naive => local_tz_offset_secs(wall_epoch),
        None => 0,
    };
    Ok(wall_epoch - offset)
}

pub fn parse_date_to_epoch_secs(raw: &str, now_epoch: i64) -> Result<i64, OsToolError> {
    parse_date_impl(raw, now_epoch, 9, true)
}

pub fn parse_query_date_to_epoch_secs(raw: &str, now_epoch: i64) -> Result<i64, OsToolError> {
    parse_date_impl(raw, now_epoch, 0, true)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventKitAuthState {
    FullAccess,
    WriteOnly,
    NotDetermined,
    DeniedOrRestricted,
}

pub fn check_full_access_state(
    state: EventKitAuthState,
    kind: &str,
) -> Result<(), OsToolError> {
    match state {
        EventKitAuthState::FullAccess => Ok(()),
        EventKitAuthState::WriteOnly => Err(OsToolError::PermissionDenied(format!(
            "{kind} has write-only permission; Full Access is required in System Settings > Privacy & Security."
        ))),
        EventKitAuthState::DeniedOrRestricted | EventKitAuthState::NotDetermined => {
            Err(OsToolError::PermissionDenied(format!(
                "{kind} access is denied or unavailable. Enable Full Access for ULTRON in System Settings > Privacy & Security."
            )))
        }
    }
}

#[cfg(target_os = "macos")]
mod eventkit_imp {
    use super::*;
    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::Bool;
    use objc2_event_kit::{
        EKAuthorizationStatus, EKCalendar, EKEntityType, EKEvent, EKEventStore, EKReminder, EKSpan,
    };
    use objc2_foundation::{
        NSArray, NSCalendar, NSCalendarUnit, NSDate, NSError, NSString,
    };
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::Duration;

    fn map_ek_status(status: EKAuthorizationStatus) -> EventKitAuthState {
        if status == EKAuthorizationStatus::FullAccess {
            EventKitAuthState::FullAccess
        } else if status == EKAuthorizationStatus::WriteOnly {
            EventKitAuthState::WriteOnly
        } else if status == EKAuthorizationStatus::NotDetermined {
            EventKitAuthState::NotDetermined
        } else {
            EventKitAuthState::DeniedOrRestricted
        }
    }

    fn request_full_access(store: &EKEventStore, entity: EKEntityType) -> Result<(), OsToolError> {
        let kind = if entity == EKEntityType::Event {
            "Calendar"
        } else {
            "Reminders"
        };
        let status = unsafe { EKEventStore::authorizationStatusForEntityType(entity) };
        let mapped = map_ek_status(status);
        if matches!(mapped, EventKitAuthState::FullAccess) {
            return Ok(());
        }
        if matches!(mapped, EventKitAuthState::NotDetermined) {
            let slot: AsyncResultSlot<(bool, Option<String>)> =
                Arc::new((Mutex::new(None), Condvar::new()));
            let cb_slot = slot.clone();
            let block = RcBlock::new(move |granted: Bool, err: *mut NSError| {
                let err_msg = if !err.is_null() {
                    Some(unsafe { (&*err).localizedDescription().to_string() })
                } else {
                    None
                };
                if let Ok(mut guard) = cb_slot.0.lock() {
                    *guard = Some((granted.as_bool(), err_msg));
                    cb_slot.1.notify_all();
                }
            });
            unsafe {
                let raw_ptr = RcBlock::as_ptr(&block);
                if entity == EKEntityType::Event {
                    store.requestFullAccessToEventsWithCompletion(raw_ptr);
                } else {
                    store.requestFullAccessToRemindersWithCompletion(raw_ptr);
                }
            }
            if let Ok((granted, _)) = wait_slot_timeout(
                &slot,
                Duration::from_secs(10),
                "permission prompt timed out",
            ) {
                if granted {
                    return Ok(());
                }
            }
            return check_full_access_state(EventKitAuthState::DeniedOrRestricted, kind);
        }
        check_full_access_state(mapped, kind)
    }

    fn find_calendar(
        store: &EKEventStore,
        entity: EKEntityType,
        calendar_name: Option<&str>,
    ) -> Option<Retained<EKCalendar>> {
        let wanted = calendar_name.map(str::trim).filter(|s| !s.is_empty())?;
        let cals = unsafe { store.calendarsForEntityType(entity) };
        cals.iter()
            .find(|cal| unsafe { cal.title().to_string() }.eq_ignore_ascii_case(wanted))
    }

    pub fn list_calendars() -> Result<Vec<String>, OsToolError> {
        let store = unsafe { EKEventStore::new() };
        request_full_access(&store, EKEntityType::Event)?;
        let cals = unsafe { store.calendarsForEntityType(EKEntityType::Event) };
        Ok(cals
            .iter()
            .map(|c| unsafe { c.title().to_string() })
            .collect())
    }

    pub fn list_events(query: &EventQuery, now_epoch: i64) -> Result<Vec<CalendarEventInfo>, OsToolError> {
        let store = unsafe { EKEventStore::new() };
        request_full_access(&store, EKEntityType::Event)?;
        let start_epoch = match query.start.as_deref().or(query.when.as_deref()) {
            Some(s) => parse_query_date_to_epoch_secs(s, now_epoch)?,
            None => parse_query_date_to_epoch_secs("today", now_epoch)?,
        };
        let end_epoch = match query.end.as_deref() {
            Some(e) => parse_query_date_to_epoch_secs(e, now_epoch)?,
            None => start_epoch + 7 * 86_400,
        };
        let start_date = NSDate::dateWithTimeIntervalSince1970(start_epoch as f64);
        let end_date = NSDate::dateWithTimeIntervalSince1970(end_epoch as f64);
        let target_cals = find_calendar(&store, EKEntityType::Event, query.calendar_name.as_deref())
            .map(|c| NSArray::from_retained_slice(&[c]));
        let predicate = unsafe {
            store.predicateForEventsWithStartDate_endDate_calendars(
                &start_date,
                &end_date,
                target_cals.as_deref(),
            )
        };
        let events = unsafe { store.eventsMatchingPredicate(&predicate) };
        let needle = query
            .query
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_lowercase);
        let limit = if query.limit == 0 { 25 } else { query.limit };
        let mut results = Vec::new();
        for ev in events.iter() {
            let title = unsafe { ev.title().to_string() };
            if let Some(ref q) = needle {
                if !title.to_lowercase().contains(q) {
                    continue;
                }
            }
            let cal_name = unsafe { ev.calendar() }
                .map(|c| unsafe { c.title().to_string() })
                .unwrap_or_else(|| "Calendar".to_string());
            let loc = unsafe { ev.location() }.map(|s| s.to_string());
            let s_ep = unsafe { ev.startDate().timeIntervalSince1970() } as i64;
            let e_ep = unsafe { ev.endDate().timeIntervalSince1970() } as i64;
            results.push(CalendarEventInfo {
                id: unsafe { ev.calendarItemIdentifier().to_string() },
                title,
                calendar: cal_name,
                start_epoch: s_ep,
                end_epoch: e_ep,
                location: loc,
            });
            if results.len() >= limit {
                break;
            }
        }
        Ok(results)
    }

    pub fn create_event(
        input: &CreateEventInput,
        now_epoch: i64,
    ) -> Result<CalendarEventInfo, OsToolError> {
        if input.title.trim().is_empty() {
            return Err(OsToolError::InvalidInput("event title is required".to_string()));
        }
        let store = unsafe { EKEventStore::new() };
        request_full_access(&store, EKEntityType::Event)?;
        let start_epoch = match input.start.as_deref().or(input.when.as_deref()) {
            Some(s) => parse_date_to_epoch_secs(s, now_epoch)?,
            None => now_epoch + 3600,
        };
        let end_epoch = match input.end.as_deref() {
            Some(e) => parse_date_to_epoch_secs(e, now_epoch)?,
            None => start_epoch + 3600,
        };
        let ev = unsafe { EKEvent::eventWithEventStore(&store) };
        let ns_title = NSString::from_str(input.title.trim());
        unsafe { ev.setTitle(Some(&ns_title)) };
        let start_date = NSDate::dateWithTimeIntervalSince1970(start_epoch as f64);
        let end_date = NSDate::dateWithTimeIntervalSince1970(end_epoch as f64);
        unsafe {
            ev.setStartDate(Some(&start_date));
            ev.setEndDate(Some(&end_date));
        }
        if let Some(ref loc) = input.location {
            let ns_loc = NSString::from_str(loc.trim());
            unsafe { ev.setLocation(Some(&ns_loc)) };
        }
        if let Some(ref notes) = input.notes {
            let ns_notes = NSString::from_str(notes);
            unsafe { ev.setNotes(Some(&ns_notes)) };
        }
        let cal = find_calendar(&store, EKEntityType::Event, input.calendar_name.as_deref())
            .or_else(|| unsafe { store.defaultCalendarForNewEvents() });
        let cal_title = cal
            .as_ref()
            .map(|c| unsafe { c.title().to_string() })
            .unwrap_or_else(|| "Calendar".to_string());
        unsafe { ev.setCalendar(cal.as_deref()) };
        unsafe { store.saveEvent_span_commit_error(&ev, EKSpan::ThisEvent, true) }
            .map_err(|e| OsToolError::Execution(e.localizedDescription().to_string()))?;
        Ok(CalendarEventInfo {
            id: unsafe { ev.calendarItemIdentifier().to_string() },
            title: input.title.trim().to_string(),
            calendar: cal_title,
            start_epoch,
            end_epoch,
            location: input.location.clone(),
        })
    }

    pub fn delete_event(
        title_or_id: &str,
        when: Option<&str>,
        now_epoch: i64,
    ) -> Result<String, OsToolError> {
        let needle = title_or_id.trim();
        if needle.is_empty() {
            return Err(OsToolError::InvalidInput(
                "event title or id is required for deletion".to_string(),
            ));
        }
        let store = unsafe { EKEventStore::new() };
        request_full_access(&store, EKEntityType::Event)?;
        let start_epoch = match when {
            Some(s) => parse_date_to_epoch_secs(s, now_epoch)? - 86_400,
            None => now_epoch - 30 * 86_400,
        };
        let end_epoch = start_epoch + 90 * 86_400;
        let start_date = NSDate::dateWithTimeIntervalSince1970(start_epoch as f64);
        let end_date = NSDate::dateWithTimeIntervalSince1970(end_epoch as f64);
        let pred =
            unsafe { store.predicateForEventsWithStartDate_endDate_calendars(&start_date, &end_date, None) };
        let events = unsafe { store.eventsMatchingPredicate(&pred) };
        let target = events
            .iter()
            .find(|ev| {
                let id = unsafe { ev.calendarItemIdentifier().to_string() };
                let title = unsafe { ev.title().to_string() };
                id == needle || title.eq_ignore_ascii_case(needle)
            })
            .ok_or_else(|| OsToolError::Execution(format!("no event matched '{needle}'")))?;
        let removed_title = unsafe { target.title().to_string() };
        unsafe { store.removeEvent_span_commit_error(&target, EKSpan::ThisEvent, true) }
            .map_err(|e| OsToolError::Execution(e.localizedDescription().to_string()))?;
        Ok(removed_title)
    }

    fn with_fetched_reminders<T: Send + 'static>(
        store: &EKEventStore,
        list_name: Option<&str>,
        handler: impl Fn(&NSArray<EKReminder>) -> Result<T, String> + Send + Sync + 'static,
    ) -> Result<T, OsToolError> {
        let cals = find_calendar(store, EKEntityType::Reminder, list_name)
            .map(|c| NSArray::from_retained_slice(&[c]));
        let pred = unsafe { store.predicateForRemindersInCalendars(cals.as_deref()) };
        let slot: AsyncResultSlot<Result<T, String>> = Arc::new((Mutex::new(None), Condvar::new()));
        let cb_slot = slot.clone();
        let empty_arr = NSArray::<EKReminder>::new();
        let block = RcBlock::new(move |arr_ptr: *mut NSArray<EKReminder>| {
            let result = if arr_ptr.is_null() {
                handler(&empty_arr)
            } else {
                handler(unsafe { &*arr_ptr })
            };
            if let Ok(mut guard) = cb_slot.0.lock() {
                *guard = Some(result);
                cb_slot.1.notify_all();
            }
        });
        unsafe { store.fetchRemindersMatchingPredicate_completion(&pred, &block) };
        wait_slot_timeout(&slot, Duration::from_secs(5), "fetching reminders timed out")?
            .map_err(OsToolError::Execution)
    }

    pub fn list_reminders(
        list_name: Option<&str>,
        include_completed: bool,
    ) -> Result<Vec<ReminderInfo>, OsToolError> {
        let store = unsafe { EKEventStore::new() };
        request_full_access(&store, EKEntityType::Reminder)?;
        with_fetched_reminders(&store, list_name, move |arr| {
            let mut out = Vec::new();
            let cal = NSCalendar::currentCalendar();
            for r in arr.iter() {
                let done = unsafe { r.isCompleted() };
                if !include_completed && done {
                    continue;
                }
                let title = unsafe { r.title().to_string() };
                let lname = unsafe { r.calendar() }
                    .map(|c| unsafe { c.title().to_string() })
                    .unwrap_or_else(|| "Reminders".to_string());
                let due_epoch = unsafe { r.dueDateComponents() }
                    .and_then(|dc| cal.dateFromComponents(&dc))
                    .map(|dt| dt.timeIntervalSince1970() as i64);
                out.push(ReminderInfo {
                    id: unsafe { r.calendarItemIdentifier().to_string() },
                    title,
                    list_name: lname,
                    completed: done,
                    due_epoch,
                });
            }
            Ok(out)
        })
    }

    pub fn create_reminder(
        input: &CreateReminderInput,
        now_epoch: i64,
    ) -> Result<ReminderInfo, OsToolError> {
        if input.title.trim().is_empty() {
            return Err(OsToolError::InvalidInput("reminder title is required".to_string()));
        }
        let store = unsafe { EKEventStore::new() };
        request_full_access(&store, EKEntityType::Reminder)?;
        let reminder = unsafe { EKReminder::reminderWithEventStore(&store) };
        let ns_title = NSString::from_str(input.title.trim());
        unsafe { reminder.setTitle(Some(&ns_title)) };
        if let Some(ref notes) = input.notes {
            let ns_notes = NSString::from_str(notes);
            unsafe { reminder.setNotes(Some(&ns_notes)) };
        }
        let mut due_epoch = None;
        if let Some(ref when_str) = input.when {
            let ep = parse_date_to_epoch_secs(when_str, now_epoch)?;
            due_epoch = Some(ep);
            let date = NSDate::dateWithTimeIntervalSince1970(ep as f64);
            let cal = NSCalendar::currentCalendar();
            let units = NSCalendarUnit::Year
                | NSCalendarUnit::Month
                | NSCalendarUnit::Day
                | NSCalendarUnit::Hour
                | NSCalendarUnit::Minute
                | NSCalendarUnit::Second;
            let comps = cal.components_fromDate(units, &date);
            unsafe { reminder.setDueDateComponents(Some(&comps)) };
        }
        let cal = find_calendar(&store, EKEntityType::Reminder, input.list_name.as_deref())
            .or_else(|| unsafe { store.defaultCalendarForNewReminders() });
        let lname = cal
            .as_ref()
            .map(|c| unsafe { c.title().to_string() })
            .unwrap_or_else(|| "Reminders".to_string());
        unsafe { reminder.setCalendar(cal.as_deref()) };
        unsafe { store.saveReminder_commit_error(&reminder, true) }
            .map_err(|e| OsToolError::Execution(e.localizedDescription().to_string()))?;
        Ok(ReminderInfo {
            id: unsafe { reminder.calendarItemIdentifier().to_string() },
            title: input.title.trim().to_string(),
            list_name: lname,
            completed: false,
            due_epoch,
        })
    }

    pub fn complete_or_delete_reminder(
        title_or_id: &str,
        list_name: Option<&str>,
        delete: bool,
    ) -> Result<String, OsToolError> {
        let needle = title_or_id.trim();
        if needle.is_empty() {
            return Err(OsToolError::InvalidInput("reminder title or id is required".to_string()));
        }
        let store = unsafe { EKEventStore::new() };
        request_full_access(&store, EKEntityType::Reminder)?;
        let target_id = with_fetched_reminders(&store, list_name, {
            let needle = needle.to_string();
            move |arr| {
                arr.iter()
                    .find(|r| {
                        let id = unsafe { r.calendarItemIdentifier().to_string() };
                        let title = unsafe { r.title().to_string() };
                        id == needle || title.eq_ignore_ascii_case(&needle)
                    })
                    .map(|r| unsafe { r.calendarItemIdentifier().to_string() })
                    .ok_or_else(|| format!("no reminder matched '{needle}'"))
            }
        })?;
        let ns_id = NSString::from_str(&target_id);
        let item = unsafe { store.calendarItemWithIdentifier(&ns_id) }
            .ok_or_else(|| OsToolError::Execution(format!("no reminder matched '{needle}'")))?;
        let reminder: Retained<EKReminder> = item
            .downcast::<EKReminder>()
            .map_err(|_| OsToolError::Execution("matched item is not a reminder".to_string()))?;
        let title = unsafe { reminder.title().to_string() };
        if delete {
            unsafe { store.removeReminder_commit_error(&reminder, true) }
                .map_err(|e| OsToolError::Execution(e.localizedDescription().to_string()))?;
        } else {
            unsafe { reminder.setCompleted(true) };
            unsafe { store.saveReminder_commit_error(&reminder, true) }
                .map_err(|e| OsToolError::Execution(e.localizedDescription().to_string()))?;
        }
        Ok(title)
    }
}

pub struct MacOsCalendarNotesAdapter {
    shortcuts: Arc<dyn ShortcutsAdapter>,
}

impl Default for MacOsCalendarNotesAdapter {
    fn default() -> Self {
        Self {
            shortcuts: Arc::new(MacOsShortcutsAdapter),
        }
    }
}

impl MacOsCalendarNotesAdapter {
    pub fn new(shortcuts: Arc<dyn ShortcutsAdapter>) -> Self {
        Self { shortcuts }
    }

    fn now_epoch() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    }

    fn parse_note_lines(raw: &str, default_folder: &str) -> Vec<NoteSummary> {
        raw.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(|line| {
                if let Some((folder, title)) = line.split_once('\t') {
                    NoteSummary {
                        title: title.trim().to_string(),
                        folder: folder.trim().to_string(),
                    }
                } else {
                    NoteSummary {
                        title: line.to_string(),
                        folder: default_folder.to_string(),
                    }
                }
            })
            .collect()
    }
}

impl CalendarNotesAdapter for MacOsCalendarNotesAdapter {
    fn list_calendars(&self) -> Result<Vec<String>, OsToolError> {
        #[cfg(target_os = "macos")]
        {
            eventkit_imp::list_calendars()
        }
        #[cfg(not(target_os = "macos"))]
        {
            Err(OsToolError::Execution("macOS only".to_string()))
        }
    }

    fn list_events(&self, range: &EventQuery) -> Result<Vec<CalendarEventInfo>, OsToolError> {
        #[cfg(target_os = "macos")]
        {
            eventkit_imp::list_events(range, Self::now_epoch())
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = range;
            Err(OsToolError::Execution("macOS only".to_string()))
        }
    }

    fn create_event(&self, input: &CreateEventInput) -> Result<CalendarEventInfo, OsToolError> {
        if !input.attendees.is_empty() {
            let clean_title = input.title.trim();
            if clean_title.is_empty() {
                return Err(OsToolError::InvalidInput("event title is required".to_string()));
            }
            let now = Self::now_epoch();
            let start_epoch = match input.start.as_deref().or(input.when.as_deref()) {
                Some(s) => parse_date_to_epoch_secs(s, now)?,
                None => now + 3600,
            };
            let end_epoch = match input.end.as_deref() {
                Some(e) => parse_date_to_epoch_secs(e, now)?,
                None => start_epoch + 3600,
            };
            let cal_name = input
                .calendar_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("");
            let loc = input.location.as_deref().unwrap_or("").trim();
            let notes = input.notes.as_deref().unwrap_or("").trim();
            let attendees_joined = input
                .attendees
                .iter()
                .map(|a| a.trim())
                .filter(|a| !a.is_empty())
                .collect::<Vec<_>>()
                .join(",");
            let start_offset = (start_epoch - now).to_string();
            let end_offset = (end_epoch - now).to_string();
            let script = r#"on run argv
set evTitle to item 1 of argv
set calName to item 2 of argv
set startOff to (item 3 of argv) as number
set endOff to (item 4 of argv) as number
set evLoc to item 5 of argv
set evNotes to item 6 of argv
set attCsv to item 7 of argv
set startDt to (current date) + startOff
set endDt to (current date) + endOff
tell application "Calendar"
    if calName is not "" then
        set targetCal to first calendar whose name is calName
    else
        set targetCal to first calendar
    end if
    tell targetCal
        set newEv to make new event with properties {summary: evTitle, start date: startDt, end date: endDt}
        if evLoc is not "" then set location of newEv to evLoc
        if evNotes is not "" then set description of newEv to evNotes
        set AppleScript's text item delimiters to ","
        repeat with addr in (text items of attCsv)
            set cleanAddr to addr as text
            if cleanAddr is not "" then
                tell newEv to make new attendee at end of attendees with properties {email: cleanAddr}
            end if
        end repeat
        set AppleScript's text item delimiters to ""
        return (uid of newEv) & "\t" & (name of targetCal)
    end tell
end tell
end run"#;
            let out = run_osascript(
                script,
                &[
                    clean_title,
                    cal_name,
                    &start_offset,
                    &end_offset,
                    loc,
                    notes,
                    &attendees_joined,
                ],
                "create calendar event with attendees",
            )?;
            let (id, cal_out) = out
                .split_once('\t')
                .unwrap_or(("calendar-invite", if cal_name.is_empty() { "Calendar" } else { cal_name }));
            return Ok(CalendarEventInfo {
                id: id.trim().to_string(),
                title: clean_title.to_string(),
                calendar: cal_out.trim().to_string(),
                start_epoch,
                end_epoch,
                location: input.location.clone(),
            });
        }
        #[cfg(target_os = "macos")]
        {
            eventkit_imp::create_event(input, Self::now_epoch())
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = input;
            Err(OsToolError::Execution("macOS only".to_string()))
        }
    }

    fn delete_event(&self, title_or_id: &str, when: Option<&str>) -> Result<String, OsToolError> {
        #[cfg(target_os = "macos")]
        {
            eventkit_imp::delete_event(title_or_id, when, Self::now_epoch())
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (title_or_id, when);
            Err(OsToolError::Execution("macOS only".to_string()))
        }
    }

    fn list_reminders(
        &self,
        list_name: Option<&str>,
        include_completed: bool,
    ) -> Result<Vec<ReminderInfo>, OsToolError> {
        #[cfg(target_os = "macos")]
        {
            eventkit_imp::list_reminders(list_name, include_completed)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (list_name, include_completed);
            Err(OsToolError::Execution("macOS only".to_string()))
        }
    }

    fn create_reminder(&self, input: &CreateReminderInput) -> Result<ReminderInfo, OsToolError> {
        #[cfg(target_os = "macos")]
        {
            eventkit_imp::create_reminder(input, Self::now_epoch())
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = input;
            Err(OsToolError::Execution("macOS only".to_string()))
        }
    }

    fn complete_reminder(
        &self,
        title_or_id: &str,
        list_name: Option<&str>,
    ) -> Result<String, OsToolError> {
        #[cfg(target_os = "macos")]
        {
            eventkit_imp::complete_or_delete_reminder(title_or_id, list_name, false)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (title_or_id, list_name);
            Err(OsToolError::Execution("macOS only".to_string()))
        }
    }

    fn delete_reminder(
        &self,
        title_or_id: &str,
        list_name: Option<&str>,
    ) -> Result<String, OsToolError> {
        #[cfg(target_os = "macos")]
        {
            eventkit_imp::complete_or_delete_reminder(title_or_id, list_name, true)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (title_or_id, list_name);
            Err(OsToolError::Execution("macOS only".to_string()))
        }
    }

    fn open_calendar_view(&self, view: &str, date: Option<&str>) -> Result<String, OsToolError> {
        let normalized = match view.trim().to_lowercase().as_str() {
            "day" | "daily" => "day view",
            "week" | "weekly" => "week view",
            "month" | "monthly" => "month view",
            "year" | "yearly" => "year view",
            other => {
                return Err(OsToolError::InvalidInput(format!(
                    "unsupported calendar view '{other}'"
                )))
            }
        };
        let offset_arg = if let Some(raw_date) = date.map(str::trim).filter(|s| !s.is_empty()) {
            let now = Self::now_epoch();
            let target = parse_query_date_to_epoch_secs(raw_date, now)?;
            (target - now).to_string()
        } else {
            String::new()
        };
        let script = r#"on run argv
set viewMode to item 1 of argv
set offsetText to item 2 of argv
tell application "Calendar"
    activate
    if viewMode is "day view" then
        switch view to day view
    else if viewMode is "week view" then
        switch view to week view
    else if viewMode is "month view" then
        switch view to month view
    else
        switch view to year view
    end if
    if offsetText is not "" then
        set targetDt to (current date) + (offsetText as number)
        view calendar at targetDt
    end if
end tell
end run"#;
        run_osascript(script, &[normalized, &offset_arg], "switch Calendar view")?;
        Ok(normalized.to_string())
    }

    fn list_notes(&self, folder: Option<&str>, limit: usize) -> Result<Vec<NoteSummary>, OsToolError> {
        let f = folder.map(str::trim).unwrap_or("");
        let max_items = limit.clamp(1, 50).to_string();
        let script = r#"on run argv
set folderName to item 1 of argv
set maxCount to (item 2 of argv) as integer
set outText to ""
tell application "Notes"
    set idx to 0
    if folderName is not "" then
        set targetNotes to notes of folder folderName
    else
        set targetNotes to notes
    end if
    repeat with n in targetNotes
        set idx to idx + 1
        set outText to outText & (name of container of n) & "\t" & (name of n) & "\n"
        if idx >= maxCount then exit repeat
    end repeat
end tell
return outText
end run"#;
        let out = run_osascript(script, &[f, &max_items], "list Apple Notes")?;
        Ok(Self::parse_note_lines(&out, if f.is_empty() { "Notes" } else { f }))
    }

    fn search_notes(&self, query: &str, limit: usize) -> Result<Vec<NoteSummary>, OsToolError> {
        let q = query.trim();
        if q.is_empty() {
            return Err(OsToolError::InvalidInput("search query cannot be empty".to_string()));
        }
        let max_items = limit.clamp(1, 50).to_string();
        let script = r#"on run argv
set qText to item 1 of argv
set maxCount to (item 2 of argv) as integer
set outText to ""
tell application "Notes"
    set idx to 0
    repeat with n in (notes whose name contains qText or body contains qText)
        set idx to idx + 1
        set outText to outText & (name of container of n) & "\t" & (name of n) & "\n"
        if idx >= maxCount then exit repeat
    end repeat
end tell
return outText
end run"#;
        let out = run_osascript(script, &[q, &max_items], "search Apple Notes")?;
        Ok(Self::parse_note_lines(&out, "Notes"))
    }

    fn get_note(&self, title: &str, folder: Option<&str>) -> Result<NoteContent, OsToolError> {
        let clean = title.trim();
        if clean.is_empty() {
            return Err(OsToolError::InvalidInput("note title is required".to_string()));
        }
        let f = folder.map(str::trim).unwrap_or("");
        let script = r#"on run argv
set noteTitle to item 1 of argv
set folderName to item 2 of argv
tell application "Notes"
    if folderName is not "" then
        set targetNote to first note of folder folderName whose name is noteTitle
    else
        set targetNote to first note whose name is noteTitle
    end if
    return (name of container of targetNote) & "\t" & (plaintext of targetNote)
end tell
end run"#;
        let out = run_osascript(script, &[clean, f], "read Apple Note")?;
        let (folder_name, body) = out.split_once('\t').unwrap_or(("Notes", out.as_str()));
        Ok(NoteContent {
            title: clean.to_string(),
            folder: folder_name.trim().to_string(),
            body: body.trim().to_string(),
        })
    }

    fn create_note(
        &self,
        title: &str,
        body: &str,
        folder: Option<&str>,
    ) -> Result<String, OsToolError> {
        let clean_title = title.trim();
        if clean_title.is_empty() {
            return Err(OsToolError::InvalidInput("note title is required".to_string()));
        }
        let f = folder.map(str::trim).unwrap_or("");
        let html_body = format!(
            "<h1>{}</h1><p>{}</p>",
            escape_html(clean_title),
            escape_html(body.trim())
        );
        let script = r#"on run argv
set noteHtml to item 1 of argv
set folderName to item 2 of argv
tell application "Notes"
    if folderName is not "" then
        make new note at folder folderName with properties {body: noteHtml}
    else
        make new note with properties {body: noteHtml}
    end if
end tell
end run"#;
        run_osascript(script, &[&html_body, f], "create Apple Note")?;
        Ok(clean_title.to_string())
    }

    fn append_note(
        &self,
        title: &str,
        text: &str,
        folder: Option<&str>,
    ) -> Result<String, OsToolError> {
        let clean_title = title.trim();
        let clean_text = text.trim();
        if clean_title.is_empty() || clean_text.is_empty() {
            return Err(OsToolError::InvalidInput(
                "note title and text are required to append".to_string(),
            ));
        }
        let f = folder.map(str::trim).unwrap_or("");
        let addition = format!("<p>{}</p>", escape_html(clean_text));
        let script = r#"on run argv
set noteTitle to item 1 of argv
set addHtml to item 2 of argv
set folderName to item 3 of argv
tell application "Notes"
    if folderName is not "" then
        set targetNote to first note of folder folderName whose name is noteTitle
    else
        set targetNote to first note whose name is noteTitle
    end if
    set body of targetNote to (body of targetNote) & addHtml
end tell
end run"#;
        run_osascript(script, &[clean_title, &addition, f], "append to Apple Note")?;
        Ok(clean_title.to_string())
    }

    fn delete_note(&self, title: &str, folder: Option<&str>) -> Result<String, OsToolError> {
        let clean_title = title.trim();
        if clean_title.is_empty() {
            return Err(OsToolError::InvalidInput("note title is required".to_string()));
        }
        let f = folder.map(str::trim).unwrap_or("");
        let script = r#"on run argv
set noteTitle to item 1 of argv
set folderName to item 2 of argv
tell application "Notes"
    if folderName is not "" then
        set targetNote to first note of folder folderName whose name is noteTitle
    else
        set targetNote to first note whose name is noteTitle
    end if
    delete targetNote
end tell
end run"#;
        run_osascript(script, &[clean_title, f], "delete Apple Note")?;
        Ok(clean_title.to_string())
    }

    fn set_timer_or_alarm(
        &self,
        op: ClockOp,
        label: Option<&str>,
        when_or_seconds: &str,
    ) -> Result<ClockOutcome, OsToolError> {
        self.execute_clock_op(op, label, Some(when_or_seconds), false)
    }

    fn execute_clock_op(
        &self,
        op: ClockOp,
        label: Option<&str>,
        when_or_seconds: Option<&str>,
        ar: bool,
    ) -> Result<ClockOutcome, OsToolError> {
        let val = when_or_seconds.unwrap_or("").trim();
        let lbl = label.unwrap_or("").trim();
        if op.requires_value() && val.is_empty() {
            return Err(OsToolError::InvalidInput(
                "duration or alarm time is required".to_string(),
            ));
        }
        let (shortcut_name, verb) = op.shortcut_and_verb();
        let payload = if shortcut_name == "ULTRON Stopwatch" {
            verb.to_string()
        } else {
            format!("{verb}|{lbl}|{val}")
        };
        self.shortcuts.run_pack_shortcut(shortcut_name, &payload, ar)?;
        let display_target = if !val.is_empty() {
            val.to_string()
        } else if !lbl.is_empty() {
            lbl.to_string()
        } else {
            verb.to_string()
        };
        Ok(ClockOutcome {
            target: display_target,
            opened_clock_only: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_parser_handles_iso_offsets_leap_years_and_relative_expressions() {
        let now = 1_700_000_000;
        assert_eq!(parse_date_to_epoch_secs("now", now).unwrap(), now);
        assert_eq!(parse_date_to_epoch_secs("+2h", now).unwrap(), now + 7200);
        assert_eq!(parse_date_to_epoch_secs("+30m", now).unwrap(), now + 1800);
        let iso_utc = parse_date_impl("2026-06-15T10:30:00Z", now, 9, false).unwrap();
        let iso_plus2 = parse_date_impl("2026-06-15T12:30:00+02:00", now, 9, false).unwrap();
        assert_eq!(iso_utc, iso_plus2);
        let query_today = parse_query_date_to_epoch_secs("today", now).unwrap();
        let create_today = parse_date_to_epoch_secs("today", now).unwrap();
        assert_eq!(create_today - query_today, 9 * 3600);
        assert!(parse_date_to_epoch_secs("2026-13-40", now).is_err());
        assert!(parse_date_to_epoch_secs("2026-02-31", now).is_err());
        assert!(parse_date_to_epoch_secs("2026-02-29", now).is_err());
        assert!(parse_date_to_epoch_secs("2024-02-29", now).is_ok());
    }

    #[test]
    fn tcc_permission_guard_rejects_denied_and_write_only_cleanly() {
        assert!(check_full_access_state(EventKitAuthState::FullAccess, "Calendar").is_ok());
        assert!(matches!(
            check_full_access_state(EventKitAuthState::WriteOnly, "Calendar"),
            Err(OsToolError::PermissionDenied(_))
        ));
        assert!(matches!(
            check_full_access_state(EventKitAuthState::DeniedOrRestricted, "Reminders"),
            Err(OsToolError::PermissionDenied(_))
        ));
    }

    #[test]
    fn info_plist_declares_macos_15_full_access_usage_descriptions() {
        let plist_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Info.plist");
        let plist = std::fs::read_to_string(&plist_path).expect("read Info.plist");
        assert!(plist.contains("NSCalendarsFullAccessUsageDescription"));
        assert!(plist.contains("NSRemindersFullAccessUsageDescription"));
        assert!(plist.contains("NSContactsUsageDescription"));
        assert!(plist.contains("NSScreenCaptureUsageDescription"));
        assert!(!plist.contains("<key>NSCalendarsUsageDescription</key>"));
        assert!(!plist.contains("<key>NSRemindersUsageDescription</key>"));
    }
}
