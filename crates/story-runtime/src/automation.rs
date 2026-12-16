use std::time::{Duration, Instant};
use story_core::engine_cmd::EngineCommand;
use story_model::{TruncationStatus, uuid::Uuid};

pub const AUTO_RETRY_DELAY: Duration = Duration::from_millis(1_500);

#[derive(Default)]
pub struct TurnAutomation {
    retry_due: Option<(Uuid, Instant)>,
    retry_spent: bool,
    auto_continue_spent: bool,
    side_retry_spent: bool,
    last_side_command: Option<EngineCommand>,
}

impl TurnAutomation {
    pub fn arm_retry(&mut self, generation_id: Uuid, now: Instant) -> bool {
        if self.retry_spent || self.retry_due.is_some() {
            return false;
        }
        self.retry_spent = true;
        self.retry_due = Some((generation_id, now + AUTO_RETRY_DELAY));
        true
    }

    pub fn take_due_retry(&mut self, now: Instant) -> bool {
        if self.retry_due.is_some_and(|(_, due)| now >= due) {
            self.cancel_retry();
            true
        } else {
            false
        }
    }

    pub fn cancel_retry(&mut self) {
        self.retry_due = None;
    }
    pub fn retry_armed(&self) -> bool {
        self.retry_due.is_some()
    }
    pub fn retry_spent(&self) -> bool {
        self.retry_spent
    }
    pub fn auto_continue_spent(&self) -> bool {
        self.auto_continue_spent
    }
    pub fn side_retry_spent(&self) -> bool {
        self.side_retry_spent
    }
    pub fn reset_turn(&mut self) {
        *self = Self::default();
    }
    pub fn note_side_command(&mut self, command: EngineCommand) {
        self.last_side_command = Some(command);
    }
    pub fn last_side_command(&self) -> Option<&EngineCommand> {
        self.last_side_command.as_ref()
    }

    pub fn observe(&mut self, command: &EngineCommand) {
        match command {
            EngineCommand::StartNewGame
            | EngineCommand::SubmitChoice { .. }
            | EngineCommand::SubmitFreeAction { .. }
            | EngineCommand::RestoreCheckpoint { .. }
            | EngineCommand::DeleteHistoryFrom { .. } => self.reset_turn(),
            EngineCommand::CancelGeneration { .. } | EngineCommand::RegenerateCurrentTurn => {
                self.cancel_retry()
            }
            EngineCommand::ContinueNarration
            | EngineCommand::SuggestAction
            | EngineCommand::GroupScene => self.note_side_command(command.clone()),
            _ => {}
        }
    }

    pub fn follow_up(
        &mut self,
        empty: bool,
        truncation: TruncationStatus,
    ) -> Option<EngineCommand> {
        if empty {
            if self.side_retry_spent {
                return None;
            }
            let command = self.last_side_command.clone()?;
            self.side_retry_spent = true;
            return Some(command);
        }
        if truncation == TruncationStatus::Auto && !self.auto_continue_spent {
            self.auto_continue_spent = true;
            self.note_side_command(EngineCommand::ContinueNarration);
            return Some(EngineCommand::ContinueNarration);
        }
        None
    }
}
