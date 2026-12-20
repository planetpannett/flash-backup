//! When scheduled tasks are due.

use chrono::{DateTime, Datelike, Duration, Local, NaiveTime, TimeZone};

use crate::model::*;

pub fn time_of(job: &BackupJob) -> NaiveTime {
    NaiveTime::parse_from_str(job.time_of_day.trim(), "%H:%M")
        .or_else(|_| NaiveTime::parse_from_str(job.time_of_day.trim(), "%H:%M:%S"))
        .unwrap_or_else(|_| NaiveTime::from_hms_opt(2, 0, 0).unwrap())
}

fn at(day: chrono::NaiveDate, t: NaiveTime) -> Option<DateTime<Local>> {
    Local.from_local_datetime(&day.and_time(t)).earliest()
}

fn on_day(job: &BackupJob, d: &DateTime<Local>) -> bool {
    job.days.contains(&DayOfWeek::from_chrono(d.weekday()))
}

pub fn previous_slot(job: &BackupJob, now: DateTime<Local>) -> Option<DateTime<Local>> {
    let t = time_of(job);
    match job.schedule {
        ScheduleKind::Daily => {
            let today = at(now.date_naive(), t)?;
            Some(if today <= now { today } else { today - Duration::days(1) })
        }
        ScheduleKind::Weekly => (0..=7).find_map(|i| {
            let slot = at(now.date_naive() - Duration::days(i), t)?;
            (slot <= now && on_day(job, &slot)).then_some(slot)
        }),
        _ => None,
    }
}

pub fn next_slot(job: &BackupJob, now: DateTime<Local>, last_success: Option<DateTime<Local>>) -> Option<DateTime<Local>> {
    if !job.enabled || job.kind == JobKind::SyncRealTime {
        return None;
    }
    let t = time_of(job);
    match job.schedule {
        ScheduleKind::Daily => {
            let today = at(now.date_naive(), t)?;
            Some(if today > now { today } else { today + Duration::days(1) })
        }
        ScheduleKind::Weekly => (0..=7).find_map(|i| {
            let slot = at(now.date_naive() + Duration::days(i), t)?;
            (slot > now && on_day(job, &slot)).then_some(slot)
        }),
        ScheduleKind::EveryHours => {
            let next = last_success.unwrap_or(job.created_at) + Duration::hours(job.every_hours.max(1) as i64);
            Some(if next < now { now } else { next })
        }
        _ => None,
    }
}

/// A failing scheduled task is tried this many times in a row, then waits for its next time.
pub const MAX_TRIES: usize = 3;

pub fn is_due(
    job: &BackupJob,
    last_success: Option<DateTime<Local>>,
    last_attempt: Option<&BackupRecord>,
    failures_in_a_row: usize,
    now: DateTime<Local>,
    engine_start: DateTime<Local>,
) -> bool {
    if !job.enabled
        || job.kind == JobKind::SyncRealTime
        || matches!(job.schedule, ScheduleKind::Manual | ScheduleKind::WhenIdle | ScheduleKind::AtShutdown)
    {
        return false;
    }
    // Back off after a failed or cancelled attempt.
    if let Some(a) = last_attempt.filter(|a| !a.is_success() && a.status != RunStatus::Partial) {
        if a.status == RunStatus::Cancelled {
            // A run the user cancelled waits for the next scheduled time.
            if job.schedule == ScheduleKind::EveryHours {
                if now - a.started < Duration::hours(job.every_hours.max(1) as i64) {
                    return false;
                }
            } else if previous_slot(job, now).map(|p| a.started >= p).unwrap_or(false) {
                return false;
            }
        } else if failures_in_a_row >= MAX_TRIES {
            // Failed several times in a row: stop retrying until the next scheduled time,
            // rather than trying (and filling the disk) every half hour.
            if job.schedule == ScheduleKind::EveryHours {
                if now - a.started < Duration::hours(job.every_hours.max(1) as i64) {
                    return false;
                }
            } else if previous_slot(job, now).map(|p| a.started >= p).unwrap_or(false) {
                return false;
            }
        } else if now - a.started < Duration::minutes(30) {
            return false; // failed: retry after 30 minutes
        }
    }
    if job.schedule == ScheduleKind::EveryHours {
        return now >= last_success.unwrap_or(job.created_at) + Duration::hours(job.every_hours.max(1) as i64);
    }
    let Some(prev) = previous_slot(job, now) else { return false };
    if last_success.map(|s| s >= prev).unwrap_or(false) {
        return false;
    }
    // Slots that happened while we were watching (engine running, task unchanged) are due.
    let watching_since = if job.modified_at > engine_start { job.modified_at } else { engine_start };
    if prev >= watching_since {
        return true;
    }
    // The slot passed while the PC was off or Flash Backup wasn't running: catch up if allowed.
    job.catch_up_missed && last_success.is_some()
}

/// "When idle" tasks: due when the PC has been idle long enough and the last run was a while ago.
pub fn idle_due(job: &BackupJob, idle_seconds: u64, last_attempt: Option<&BackupRecord>, now: DateTime<Local>) -> bool {
    if !job.enabled || job.schedule != ScheduleKind::WhenIdle || job.kind == JobKind::SyncRealTime {
        return false;
    }
    if idle_seconds < (job.idle_minutes.max(1) as u64) * 60 {
        return false;
    }
    match last_attempt {
        Some(a) => now - a.started >= Duration::hours(job.min_hours_between_runs.max(1) as i64),
        None => true,
    }
}

/// "At shutdown" tasks that should run now (not too soon after the last run).
pub fn shutdown_due(job: &BackupJob, last_attempt: Option<&BackupRecord>, now: DateTime<Local>) -> bool {
    if !job.enabled || job.schedule != ScheduleKind::AtShutdown || job.kind == JobKind::SyncRealTime {
        return false;
    }
    match last_attempt {
        Some(a) => now - a.started >= Duration::hours(job.min_hours_between_runs.max(0) as i64),
        None => true,
    }
}
