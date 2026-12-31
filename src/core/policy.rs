// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Denizprof. Additional terms: see NOTICE.
//! Decides which background tabs sleep or switch off. Pure: execution happens in `app`.
use super::tabs::{Tab, TabId, TabState};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

const GIB: u64 = 1024 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Pressure {
    Low,
    Moderate,
    High,
    Critical,
}

impl Pressure {
    /// Judged relative to the machine, with absolute floors: little free memory hurts anywhere.
    pub fn classify(total: u64, available: u64) -> Self {
        if total == 0 {
            return Self::Low;
        }
        let relative = match available as f64 / total as f64 {
            f if f < 0.08 => Self::Critical,
            f if f < 0.15 => Self::High,
            f if f < 0.25 => Self::Moderate,
            _ => Self::Low,
        };
        let floor = match available {
            a if a < GIB / 2 => Self::Critical,
            a if a < GIB => Self::High,
            _ => Self::Low,
        };
        relative.max(floor)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Saver {
    Relaxed,
    #[default]
    Balanced,
    Maximum,
}

#[derive(Clone, Copy, Debug)]
pub struct Rules {
    pub sleep_after: Duration,
    pub off_after: Option<Duration>,
    pub sleep_under: Pressure,
    pub off_under: Pressure,
    pub min_idle: Duration,
    pub max_off_per_pass: usize,
}

impl Saver {
    pub fn rules(self) -> Rules {
        let minutes = |m: u64| Duration::from_secs(m * 60);
        match self {
            Self::Relaxed => Rules {
                sleep_after: minutes(30),
                off_after: None,
                sleep_under: Pressure::High,
                off_under: Pressure::Critical,
                min_idle: minutes(5),
                max_off_per_pass: 2,
            },
            Self::Balanced => Rules {
                sleep_after: minutes(10),
                off_after: None,
                sleep_under: Pressure::Moderate,
                off_under: Pressure::High,
                min_idle: minutes(2),
                max_off_per_pass: 3,
            },
            Self::Maximum => Rules {
                sleep_after: minutes(2),
                off_after: Some(minutes(30)),
                sleep_under: Pressure::Low,
                off_under: Pressure::Moderate,
                min_idle: Duration::from_secs(30),
                max_off_per_pass: 5,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Sleep(TabId),
    SwitchOff(TabId),
}

pub fn evaluate(tabs: &[Tab], rules: &Rules, pressure: Pressure, now: Instant) -> Vec<Action> {
    let mut idle: Vec<_> = tabs
        .iter()
        .filter(|t| t.sleep_blocker().is_none())
        .map(|t| (now.saturating_duration_since(t.last_active), t))
        .collect();
    idle.sort_by_key(|(d, _)| std::cmp::Reverse(*d));

    let due = |idle: Duration, after: Option<Duration>, under: Pressure| {
        after.is_some_and(|a| idle >= a) || (pressure >= under && idle >= rules.min_idle)
    };
    let sleep = idle
        .iter()
        .filter(|(d, t)| t.state == TabState::Awake && due(*d, Some(rules.sleep_after), rules.sleep_under))
        .map(|(_, t)| Action::Sleep(t.id));
    let off = idle
        .iter()
        .filter(|(d, t)| t.state == TabState::Asleep && !t.unsaved && due(*d, rules.off_after, rules.off_under))
        .map(|(_, t)| Action::SwitchOff(t.id))
        .take(rules.max_off_per_pass);
    sleep.chain(off).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(id: TabId, state: TabState, idle_minutes: u64, now: Instant) -> Tab {
        Tab { state, last_active: now - Duration::from_secs(idle_minutes * 60), ..Tab::new(id, "https://a.com", false) }
    }
    /// A clock far enough from process start to subtract from.
    fn clock() -> Instant {
        Instant::now() + Duration::from_secs(86_400)
    }

    #[test]
    fn pressure_scales_with_the_machine() {
        assert_eq!(Pressure::classify(64 * GIB, 20 * GIB), Pressure::Low);
        assert_eq!(Pressure::classify(8 * GIB, 8 * GIB / 5), Pressure::Moderate);
        assert_eq!(Pressure::classify(2 * GIB, 900 * 1024 * 1024), Pressure::High);
        assert_eq!(Pressure::classify(64 * GIB, GIB / 4), Pressure::Critical);
        assert_eq!(Pressure::classify(0, 0), Pressure::Low);
    }

    #[test]
    fn idle_tabs_sleep_oldest_first() {
        let now = clock();
        let tabs = [
            tab(1, TabState::Awake, 11, now),
            tab(2, TabState::Awake, 60, now),
            tab(3, TabState::Awake, 9, now),
            tab(4, TabState::Active, 90, now),
        ];
        assert_eq!(evaluate(&tabs, &Saver::Balanced.rules(), Pressure::Low, now), [Action::Sleep(2), Action::Sleep(1)]);
    }

    #[test]
    fn protected_tabs_never_sleep() {
        let now = clock();
        let base = || tab(1, TabState::Awake, 999, now);
        let tabs = [
            Tab { audible: true, ..base() },
            Tab { keep_awake: true, ..base() },
            Tab { capturing: true, ..base() },
            Tab { downloads: 1, ..base() },
            Tab { loading: true, ..base() },
            Tab { url: url_internal(), ..base() },
        ];
        assert!(evaluate(&tabs, &Saver::Maximum.rules(), Pressure::Critical, now).is_empty());
    }
    fn url_internal() -> String {
        super::super::url::NEW_TAB.into()
    }

    #[test]
    fn switching_off_is_capped_and_needs_pressure() {
        let now = clock();
        let tabs: Vec<_> = (1..=9).map(|i| tab(i, TabState::Asleep, 20 + u64::from(i), now)).collect();
        let rules = Saver::Balanced.rules();
        assert!(evaluate(&tabs, &rules, Pressure::Moderate, now).is_empty());
        assert_eq!(
            evaluate(&tabs, &rules, Pressure::High, now),
            [Action::SwitchOff(9), Action::SwitchOff(8), Action::SwitchOff(7)]
        );
    }

    #[test]
    fn maximum_switches_off_by_time_alone() {
        let now = clock();
        let tabs = [tab(1, TabState::Asleep, 31, now), tab(2, TabState::Off, 99, now)];
        assert_eq!(evaluate(&tabs, &Saver::Maximum.rules(), Pressure::Low, now), [Action::SwitchOff(1)]);
    }

    #[test]
    fn typed_text_is_never_thrown_away() {
        let now = clock();
        let tabs = [Tab { unsaved: true, ..tab(1, TabState::Asleep, 999, now) }];
        assert!(evaluate(&tabs, &Saver::Maximum.rules(), Pressure::Critical, now).is_empty());
    }
}
