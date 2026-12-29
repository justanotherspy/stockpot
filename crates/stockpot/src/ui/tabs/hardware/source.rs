//! Where the Hardware pages get what they show: what fwupd has waiting with
//! the checks that go before it, and what the laptop is. The pages ask
//! through this, so that a test can answer in place of fwupd, `/sys` and
//! `/proc`. Every answer only reads.

use freezer::{Fact, Firmware};

/// What the pages ask about the laptop.
pub(super) trait Machine: Send + Sync {
    /// The firmware updates that are waiting, and what stands in their way.
    fn firmware(&self) -> Firmware;

    /// What the laptop is: model, firmware, battery, disks, memory, kernel.
    fn facts(&self) -> Vec<Fact>;
}

/// fwupd, `/sys` and `/proc`, through the freezer crate.
pub(super) struct Real;

impl Machine for Real {
    fn firmware(&self) -> Firmware {
        freezer::firmware()
    }

    fn facts(&self) -> Vec<Fact> {
        freezer::laptop_facts()
    }
}

/// A laptop that answers from what a test gave it.
#[cfg(test)]
pub(super) mod fake {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use freezer::{Check, Mark, Update};

    use super::*;

    /// Answers from what it holds, and counts how often fwupd was asked.
    #[derive(Default)]
    pub(crate) struct Fake {
        /// What fwupd has waiting.
        pub firmware: Firmware,
        /// What the laptop is.
        pub facts: Vec<Fact>,
        /// How often the firmware was asked for.
        pub asked: AtomicUsize,
    }

    impl Fake {
        /// How often the firmware was asked for so far.
        pub(crate) fn asked(&self) -> usize {
            self.asked.load(Ordering::SeqCst)
        }
    }

    impl Machine for Fake {
        fn firmware(&self) -> Firmware {
            self.asked.fetch_add(1, Ordering::SeqCst);
            self.firmware.clone()
        }

        fn facts(&self) -> Vec<Fact> {
            self.facts.clone()
        }
    }

    fn check(name: &str, detail: &str, mark: Mark) -> Check {
        Check { name: name.into(), detail: detail.into(), mark }
    }

    /// Two updates that could go in now, one of them with a restart, and a
    /// backup that is a little old.
    pub(crate) fn waiting() -> Firmware {
        Firmware {
            available: true,
            note: None,
            updates: vec![
                Update {
                    id: "aa11".into(),
                    name: "Engine".into(),
                    current: "1.0".into(),
                    new: "1.2".into(),
                    urgency: Some("High".into()),
                    reboot: true,
                    ac: true,
                    problem: None,
                },
                Update {
                    id: "bb22".into(),
                    name: "Reader".into(),
                    current: "5".into(),
                    new: "6".into(),
                    ..Update::default()
                },
            ],
            checks: vec![
                check("Power", "on the charger", Mark::Good),
                check("Battery", "80%", Mark::Good),
                check("Lid", "open", Mark::Good),
                check("Backup", "checked 9 days ago, in ~/safe", Mark::Warn),
            ],
            blocked: Vec::new(),
            word: "flash".into(),
            command: "stockpot stove --apply".into(),
        }
    }

    /// A laptop on battery with too little charge: nothing may go in.
    pub(crate) fn on_battery() -> Firmware {
        Firmware {
            checks: vec![
                check("Power", "on battery, and Engine needs the charger", Mark::Bad),
                check("Battery", "20%, and firmware wants 30% or more", Mark::Bad),
                check("Lid", "closed", Mark::Warn),
                check("Backup", "none yet", Mark::Warn),
            ],
            blocked: vec!["the charger is not plugged in, and Engine needs it".into()],
            ..waiting()
        }
    }

    /// What `/sys`, `/proc` and `df` said about a made-up laptop.
    pub(crate) fn facts() -> Vec<Fact> {
        let fact = |part: &str, name: &str, value: &str, percent, mark| Fact {
            part: part.into(),
            name: name.into(),
            value: value.into(),
            percent,
            mark,
        };
        vec![
            fact("Machine", "Model", "Framework Laptop 13", None, Mark::Plain),
            fact("Machine", "BIOS", "03.05, from 2026-08-01", None, Mark::Plain),
            fact("Machine", "Memory", "32.0 GB, 12.0 GB free", Some(62), Mark::Plain),
            fact("Machine", "Kernel", "6.18.3", None, Mark::Plain),
            fact("Battery", "Charge", "64%, charging", Some(64), Mark::Good),
            fact("Battery", "Health", "91% of what it held when new", Some(91), Mark::Good),
            fact("Disks", "/", "410 GB of 500 GB used", Some(82), Mark::Plain),
            fact("Disks", "/home", "480 GB of 500 GB used", Some(96), Mark::Warn),
        ]
    }
}
