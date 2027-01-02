//! What the window tells the user: how something went, and what is wrong.
//!
//! A [`Notice`] is a sentence with a [`Level`]. [`Notices`] knows which ones are
//! on screen and until when. Neither draws anything: `ui/notices.rs` does, in the
//! colours that `theme.rs` has for each level.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use syzygy_document::files::safe_to_show;

/// How long a notice stays that goes away by itself.
pub const SHOWN_FOR: Duration = Duration::from_secs(30);

/// How much a notice matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// Something went as it should.
    Info,
    /// Something is not quite as the user asked, but it goes on.
    Warning,
    /// Something did not work.
    Error,
}

impl Level {
    /// Every level, the mildest first.
    pub const ALL: [Self; 3] = syzygy_engine::all_variants!(Level: Info, Warning, Error);

    /// How long a notice of this level stays; `None` until the user dismisses it.
    #[must_use]
    pub const fn shown_for(self) -> Option<Duration> {
        match self {
            Self::Info | Self::Warning => Some(SHOWN_FOR),
            Self::Error => None,
        }
    }
}

/// Something to tell the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    /// How much it matters.
    pub level: Level,
    /// What there is to say, in a sentence.
    pub text: String,
    /// How long it stays, if not until it is dismissed or replaced.
    shown_for: Option<Duration>,
    job: Option<u64>,
}

impl Notice {
    fn new(level: Level, text: impl Into<String>) -> Self {
        Self {
            level,
            // It may quote a file, which can have anything in it.
            text: safe_to_show(&text.into()),
            shown_for: level.shown_for(),
            job: None,
        }
    }

    /// Something went as it should.
    pub fn info(text: impl Into<String>) -> Self {
        Self::new(Level::Info, text)
    }

    /// One dismissible notice for a job, even while its text changes.
    pub fn progress(job: u64, text: impl Into<String>) -> Self {
        Self {
            job: Some(job),
            ..Self::info(text).until_replaced()
        }
    }

    /// Keep a pending dismiss click through progress updates, but never
    /// let it reach the final result or a later job.
    #[must_use]
    pub fn dismiss_key(&self) -> impl std::hash::Hash + std::fmt::Debug {
        self.job.ok_or(self.text.as_str())
    }

    /// Something is not quite as the user asked, but it goes on.
    pub fn warning(text: impl Into<String>) -> Self {
        Self::new(Level::Warning, text)
    }

    /// Something did not work.
    pub fn error(text: impl Into<String>) -> Self {
        Self::new(Level::Error, text)
    }

    /// The same, but it does not go away by itself: for something that is still
    /// going on, whose end is told by another notice.
    #[must_use]
    pub fn until_replaced(self) -> Self {
        Self {
            shown_for: None,
            ..self
        }
    }
}

/// How something went: what was done, or why it was not.
impl From<Result<String, String>> for Notice {
    fn from(result: Result<String, String>) -> Self {
        result.map_or_else(Self::error, Self::info)
    }
}

/// What a notice is about. There is one notice at most about each, and a new one
/// takes the place of the one before. They are shown in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Topic {
    /// The sound output.
    Output,
    /// The sound files that the tracks ask for.
    Sounds,
    /// What the app keeps for itself, as it was found at the start.
    Storage,
    /// The copy of unsaved changes that is kept while the app runs.
    Copy,
    /// The settings of the app, when they cannot be kept.
    Settings,
    /// The last thing the user asked for, such as saving or opening.
    Action,
    /// The export: it ends while the user is busy with something else, and must
    /// not hide how that went.
    Export,
}

impl Topic {
    /// What screen readers and tests call the cross that dismisses its notice.
    #[must_use]
    pub const fn dismiss_name(self) -> &'static str {
        match self {
            Self::Output => "Dismiss the notice about the sound output",
            Self::Sounds => "Dismiss the notice about the sound files",
            Self::Storage => "Dismiss the notice about the files the app keeps",
            Self::Copy => "Dismiss the notice about the copy of unsaved changes",
            Self::Settings => "Dismiss the notice about the settings",
            Self::Action => "Dismiss the notice about the last action",
            Self::Export => "Dismiss the notice about the export",
        }
    }
}

/// A notice on screen.
#[derive(Debug)]
struct Posted {
    notice: Notice,
    /// When it goes away by itself, if it does.
    until: Option<Instant>,
}

/// The notices on screen.
#[derive(Debug, Default)]
pub struct Notices {
    posted: BTreeMap<Topic, Posted>,
    /// What [`follow`](Self::follow) was told last about each topic.
    followed: BTreeMap<Topic, Notice>,
}

impl Notices {
    /// Shows `notice` from `now` on, in place of the one there was about `topic`.
    pub fn post(&mut self, topic: Topic, notice: Notice, now: Instant) {
        let until = notice.shown_for.and_then(|time| now.checked_add(time));
        self.posted.insert(topic, Posted { notice, until });
    }

    /// Shows what is wrong with `topic` for as long as it is, as told in every
    /// frame. It is posted when it starts or changes, so that once it was
    /// dismissed it does not come right back. Returns whether that was so.
    pub fn follow(&mut self, topic: Topic, wrong: Option<Notice>, now: Instant) -> bool {
        if self.followed.get(&topic) == wrong.as_ref() {
            return false;
        }
        if let Some(notice) = wrong {
            self.followed.insert(topic, notice.clone());
            self.post(topic, notice, now);
        } else {
            self.followed.remove(&topic);
            self.take(topic);
        }
        true
    }

    /// Has what is wrong with `topic` posted again by the next
    /// [`follow`](Self::follow), even if it was dismissed: the user ran into it.
    pub fn remind(&mut self, topic: Topic) {
        self.followed.remove(&topic);
    }

    /// Takes the notice about `topic` off the screen: it was dismissed, or is no
    /// longer true. Returns it, if there was one.
    pub fn take(&mut self, topic: Topic) -> Option<Notice> {
        self.posted.remove(&topic).map(|posted| posted.notice)
    }

    /// Takes those off the screen whose time is over.
    pub fn expire(&mut self, now: Instant) {
        self.posted
            .retain(|_, posted| posted.until.is_none_or(|until| now < until));
    }

    /// How long from `now` until the next one goes away by itself, if any does.
    #[must_use]
    pub fn next_end(&self, now: Instant) -> Option<Duration> {
        let ends = self.posted.values().filter_map(|posted| posted.until);
        ends.min().map(|end| end.saturating_duration_since(now))
    }

    /// The notice about `topic`, if there is one.
    #[must_use]
    pub fn about(&self, topic: Topic) -> Option<&Notice> {
        self.posted.get(&topic).map(|posted| &posted.notice)
    }

    /// All of them, in the order to show them in.
    pub fn iter(&self) -> impl Iterator<Item = (Topic, &Notice)> {
        self.posted
            .iter()
            .map(|(topic, posted)| (*topic, &posted.notice))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOMENT: Duration = Duration::from_millis(1);

    #[test]
    fn notice_levels_run_from_the_mildest_to_the_most_serious() {
        let notices = [
            Notice::info("Saved"),
            Notice::warning("Saved, but"),
            Notice::error("Not saved"),
        ];
        assert_eq!(notices.map(|notice| notice.level), Level::ALL);
    }

    #[test]
    fn only_an_error_waits_for_the_user() {
        let start = Instant::now();
        for (notice, stays) in [
            (Notice::info("Saved"), false),
            (Notice::warning("Saved, but"), false),
            (Notice::error("Not saved"), true),
            (Notice::info("Saving…").until_replaced(), true),
        ] {
            let mut notices = Notices::default();
            notices.post(Topic::Action, notice.clone(), start);
            let before = SHOWN_FOR.saturating_sub(MOMENT);
            notices.expire(start + before);
            assert_eq!(notices.about(Topic::Action), Some(&notice));
            let left = notices.next_end(start + before);
            assert_eq!(left, (!stays).then_some(MOMENT));
            notices.expire(start + SHOWN_FOR);
            assert_eq!(notices.about(Topic::Action).is_some(), stays);
        }
    }

    #[test]
    fn a_new_notice_replaces_only_the_one_about_the_same() {
        let start = Instant::now();
        let mut notices = Notices::default();
        notices.post(Topic::Action, Notice::error("Not saved"), start);
        notices.post(Topic::Sounds, Notice::warning("No file"), start);
        let later = start + SHOWN_FOR / 2;
        notices.post(Topic::Action, Notice::info("Saved"), later);
        let shown: Vec<_> = notices
            .iter()
            .map(|(topic, notice)| (topic, notice.text.as_str()))
            .collect();
        assert_eq!(
            shown,
            [(Topic::Sounds, "No file"), (Topic::Action, "Saved")]
        );
        // Each has its own time.
        assert_eq!(notices.next_end(later), Some(SHOWN_FOR / 2));
        notices.expire(start + SHOWN_FOR);
        assert_eq!(notices.about(Topic::Sounds), None);
        assert_eq!(notices.take(Topic::Action), Some(Notice::info("Saved")));
        assert_eq!(notices.take(Topic::Action), None);
        assert_eq!(notices.next_end(later), None);
    }

    #[test]
    fn what_is_still_wrong_does_not_come_back_once_it_was_dismissed() {
        let now = Instant::now();
        let mut notices = Notices::default();
        let lost = || Some(Notice::error("Lost"));
        notices.follow(Topic::Output, lost(), now);
        assert_eq!(notices.take(Topic::Output), lost());
        notices.follow(Topic::Output, lost(), now);
        assert_eq!(notices.about(Topic::Output), None);
        // Until the user runs into it.
        notices.remind(Topic::Output);
        notices.follow(Topic::Output, lost(), now);
        assert_eq!(notices.about(Topic::Output), lost().as_ref());
        // Something else is wrong, then nothing, then the same as at first.
        notices.follow(Topic::Output, Some(Notice::error("None")), now);
        assert!(notices.about(Topic::Output).is_some());
        notices.follow(Topic::Output, None, now);
        assert_eq!(notices.about(Topic::Output), None);
        notices.follow(Topic::Output, lost(), now);
        assert_eq!(notices.about(Topic::Output), lost().as_ref());
    }

    #[test]
    fn a_result_is_told_as_a_message_or_an_error() {
        assert_eq!(Notice::from(Ok("Done".to_owned())), Notice::info("Done"));
        assert_eq!(Notice::from(Err("No".to_owned())), Notice::error("No"));
    }
}
