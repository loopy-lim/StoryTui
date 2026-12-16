//! Top-level engine orchestration.
//!
//! Two layers live here:
//!
//! - [`commit_turn`] (W3) — the high-level "validate + atomically apply one
//!   patch" primitive. Bumps `revision`; does **not** bump `turn`.
//! - [`reduce`] (W5) — the Elm-style command/effect boundary. Given an
//!   [`EngineState`] + [`EngineCommand`] + [`StoryPack`], it produces a
//!   [`Transition`] (new state + described [`EngineEffect`]s + audit log)
//!   without performing any HTTP/FS/UI work itself (ADR-003). The host app
//!   interprets the effects.
//!
//! # Checkpoints & late-discard invariants
//!
//! - On [`EngineCommand::SubmitChoice`] the current `game` is snapshotted as
//!   [`PendingGeneration::checkpoint`]. A later failed [`EngineCommand::AcceptGeneration`]
//!   or a [`EngineCommand::CancelGeneration`] restores it byte-identically —
//!   the committed stable state is never corrupted by a partial commit.
//! - A late/mismatched `AcceptGeneration` (no pending generation, or a
//!   `generation_id` that does not match) is silently discarded: the returned
//!   [`Transition`] is identity (state unchanged, no effects).

use std::collections::BTreeMap;

use sha2::Digest;
use story_model::chrono::Utc;
use story_model::uuid::Uuid;
use story_model::{
    ActionType, AppViewModel, CharacterId, CharacterState, ChoiceRef, DirectorPlan,
    DirectorRequest, DomainErrorView, Emotion, GameState, GeneratedTurnDraft, HistoryEntry,
    LoadingState, MediaCue, PackMetadata, ParsedAction, SavePayload, Screen, StateChangeLog,
    StatePatch, StoryPack, StoryRules, TruncationStatus, TurnRequest, TurnSummary, WriterFinish,
    WriterRequest,
};

use crate::director::{ValidatedPlan, validate_plan};
use crate::engine_cmd::{EngineCommand, EngineEffect};
use crate::error::{
    CoreError, ENGINE_GENERATION_IN_FLIGHT, ENGINE_INVALID_MEDIA_CUE, ENGINE_NO_CHOICES,
    ENGINE_UNKNOWN_CHOICE,
};
use crate::prompt_context::{build_prompt, build_prompt_with_choice};
use crate::reducer::{ApplyResult, apply_patch};
use crate::writer::{WriterResult, finalize_writer_output};

/// Sentinel `player_choice_id` for the opening generation (no player choice).
const OPENING_CHOICE_ID: &str = "__opening__";
/// Sentinel `player_choice_id` for a free-text action (no prepared choice).
const FREE_ACTION_CHOICE_ID: &str = "__free_action__";
/// Sentinel `player_choice_id` for a narration continuation (no new turn).
const CONTINUE_CHOICE_ID: &str = "__continue__";
/// Sentinel `player_choice_id` for a suggested-action request (commits
/// nothing).
const SUGGEST_CHOICE_ID: &str = "__suggest__";
/// Sentinel `player_choice_id` for a group-scene side generation (attaches to
/// the last committed turn, like a continuation).
const GROUP_SCENE_CHOICE_ID: &str = "__group_scene__";
/// Maximum number of committed-state checkpoints retained for
/// [`EngineCommand::RestoreCheckpoint`].
const CHECKPOINT_RING: usize = 8;
/// Slot id the engine writes to on autosave (after each accepted turn).
pub const AUTOSAVE_SLOT: &str = "autosave";
/// Cap on the in-memory audit tail kept on [`EngineState`] for the save
/// payload. Larger histories are truncated to the most recent entries so
/// saves stay compact.
const AUDIT_TAIL_CAP: usize = 1024;
/// Maximum number of stored narrations per turn in the variant cycling UI
/// (both the undo-seeded [`EngineState::variant_pool`] and the committed
/// turn's [`EngineState::current_variants`] list).
pub const VARIANT_CAP: usize = 8;

/// Validate + atomically apply a generated patch for one turn (W3 primitive).
///
/// Delegates to [`apply_patch`]; bumped `revision` lives on the returned
/// [`ApplyResult::state`]. The `turn` field is **not** advanced here —
/// [`reduce`] owns turn-tick semantics.
pub fn commit_turn(
    state: &GameState,
    rules: &StoryRules,
    patch: &StatePatch,
    generation_id: Uuid,
) -> Result<ApplyResult, CoreError> {
    apply_patch(state, rules, patch, generation_id)
}

// ---------------------------------------------------------------------------
// Engine state
// ---------------------------------------------------------------------------

/// Which pipeline produces the player-visible narration language.
///
/// `Ko` (default) asks the model for Korean narration directly. `EnTranslate`
/// runs the EN-first pipeline: the model narrates in English, the engine
/// intercepts the draft before commit ([`PendingGeneration::awaiting_translation`]),
/// the host performs a separate translation pass, and the committed
/// [`HistoryEntry`] keeps the Korean text in `narration` with the English
/// source alongside in `narration_source_en`.
///
/// Session-only like [`EngineState::use_director_writer`]: set by the host
/// (never flipped by the engine itself) and reset to the default on a fresh
/// [`EngineState`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NarrationLanguage {
    /// Native Korean single-pass narration (MVP default).
    #[default]
    Ko,
    /// English narration + separate Korean translation pass. Serializes as
    /// `"en-translate"` (the host config's TOML value for this knob).
    #[serde(rename = "en-translate")]
    EnTranslate,
}

/// The engine's full state between commands. Plain data: no provider handle,
/// no terminal handle. Cloning it is cheap enough for the test-driven slice;
/// the host app keeps one `EngineState` and replaces it with each
/// [`Transition::state`].
#[derive(Clone, Debug)]
pub struct EngineState {
    /// The committed stable game state. When `pending` is `Some`, this is the
    /// pre-choice checkpoint (the in-flight turn has NOT been applied yet).
    pub game: GameState,
    /// Pack metadata carried for the view (title, etc.) so the engine does not
    /// need the full `StoryPack` on every render.
    pub pack_metadata: PackMetadata,
    /// The in-flight generation, if any. At most one is ever pending.
    pub pending: Option<PendingGeneration>,
    /// A failed generation that can be retried from its original checkpoint.
    /// Failed requests are no longer loading, but the player can retry them.
    pub retry_pending: Option<PendingGeneration>,
    /// Attempted `generation_id`s for the current pending turn (diagnostics /
    /// regenerate). Length 1 on a fresh request; grows by one per
    /// [`EngineCommand::RegenerateCurrentTurn`]. Cleared when the turn is
    /// accepted, cancelled, or failed.
    pub lineage: Vec<Uuid>,
    /// Committed-state ring for [`EngineCommand::RestoreCheckpoint`]. A new
    /// entry is pushed each time a turn is accepted; the ring keeps the most
    /// recent [`CHECKPOINT_RING`] entries.
    pub checkpoints: Vec<Checkpoint>,
    /// Tail of the field-level audit log accumulated across accepted turns.
    /// Bounded to the most recent [`AUDIT_TAIL_CAP`] entries so saves stay
    /// compact; included in [`EngineState::snapshot_payload`].
    pub audit_tail: Vec<StateChangeLog>,
    /// When `true` (default), the engine emits a [`EngineEffect::PersistStableState`]
    /// effect after each accepted turn, writing to the [`AUTOSAVE_SLOT`].
    /// Disable for headless benchmarks / tests that don't persist.
    pub autosave_on_accept: bool,
    /// When `true`, [`EngineCommand::SubmitChoice`] / [`EngineCommand::SubmitFreeAction`]
    /// route through the optional Director → Writer two-stage path (W10,
    /// ST-033/034): the engine emits [`EngineEffect::RequestDirector`] and
    /// expects [`EngineCommand::AcceptDirectorPlan`] →
    /// [`EngineEffect::RequestWriter`] → [`EngineCommand::AcceptWriterFinish`].
    ///
    /// **Default `false` (ADR-005, load-bearing):** the MVP single-call path
    /// ([`EngineEffect::RequestGeneration`] / [`EngineCommand::AcceptGeneration`])
    /// stays the default until a real 20-turn A/B gate proves the 2-stage path
    /// is at least as good. The flag is never flipped by the engine itself.
    pub use_director_writer: bool,
    /// Narration pipeline language for the single-pass generation path
    /// ([`NarrationLanguage`]). Defaults to [`NarrationLanguage::Ko`]; the host
    /// opts into the EN-first pipeline by setting this after constructing or
    /// restoring the state (same precedent as [`Self::use_director_writer`]).
    /// Never flipped by the engine itself; not part of the save payload — a
    /// resumed session re-applies the host's choice (M3).
    pub narration_language: NarrationLanguage,
    /// Session lorebook override installed by
    /// [`EngineCommand::SetLorebookEntries`]. When `Some`, every subsequent
    /// prompt builds and matches against these entries instead of
    /// `pack.lorebook.entries` (book-level settings still come from the
    /// pack). Cleared by a fresh [`EngineCommand::StartNewGame`]. Session
    /// state only — deliberately not part of the save payload (the host
    /// persists lore edits to `lorebook.toml` when that file exists).
    pub lorebook_override: Option<Vec<story_model::LorebookEntry>>,
    /// One-sentence suggested player action from the latest
    /// [`EngineCommand::SuggestAction`] completion, waiting for the host to
    /// collect it via [`EngineState::take_suggested_action`]. Transient
    /// session memory: never persisted, never applied to game state.
    pub suggested_action: Option<String>,
    /// Session-only variant pool: narrations discarded by an undo, keyed by
    /// the undone turn number. [`EngineCommand::RestoreCheckpoint`] seeds
    /// it; the next commit of the same turn consumes it into
    /// `current_variants`. Per-turn cap [`VARIANT_CAP`], never serialized
    /// into saves — a restart drops pending variants by design.
    pub variant_pool: BTreeMap<u32, Vec<String>>,
    /// Variant list for the LAST committed turn when the pool held entries
    /// for it: `(turn, current index, [accepted narration, ...variants])`.
    /// [`EngineCommand::CycleTurnVariant`] rotates the displayed narration
    /// through this list; the index tracks the shown entry so the view badge
    /// and wraparound stay exact. Session memory only.
    pub current_variants: Option<(u32, usize, Vec<String>)>,
    /// Truncation status of the displayed turn's prose (AC-8: at most one
    /// defensive re-call per turn). Set at Writer accept time from
    /// `finish_reason == "length"`: [`TruncationStatus::Auto`] when this turn
    /// has not spent its narration repair, [`TruncationStatus::ManualOnly`]
    /// when it has. Cleared on the next regular turn request/commit; a
    /// continue/scene accept that appends prose demotes `Auto` to
    /// `ManualOnly` (the one auto-continue was spent). Session memory only —
    /// never persisted.
    pub truncation: TruncationStatus,
    /// `true` when the last side-generation accept (continue / suggest /
    /// group scene) found an empty narration and applied nothing. The host
    /// may re-dispatch the same side command once and/or toast — the engine
    /// never re-dispatches on its own. A non-empty side accept, a regular
    /// turn request/commit, or a rewind clears it. Session memory only.
    pub empty_side_result: bool,
    /// Consecutive hard narration-quality failures (after the automatic
    /// repair budget is spent). Bumped by
    /// [`narration_repair_failed`]; cleared on a successful normal-turn
    /// accept. Drives forced-beat injection on regenerate for weak local
    /// models. Session memory only.
    pub quality_pressure: u8,
    /// Last hard-fail [`crate::narration_quality::NarrationQualityReport`]
    /// retained for diagnostics after the repair budget is exhausted.
    /// Cleared on a successful normal-turn accept. Session memory only.
    pub last_narration_quality: Option<crate::narration_quality::NarrationQualityReport>,
}

/// A committed-state snapshot the player can rewind to via
/// [`EngineCommand::RestoreCheckpoint`].
#[derive(Clone, Debug)]
pub struct Checkpoint {
    /// Stable unique id for this checkpoint (the host surfaces it as a
    /// restore target).
    pub id: Uuid,
    /// The committed `GameState` at the moment this checkpoint was taken.
    pub game: GameState,
}

/// A generation the engine has requested but not yet resolved.
#[derive(Clone, Debug)]
pub struct PendingGeneration {
    /// Unique id, echoed by the provider's `GeneratedTurnDraft.generation_id`.
    pub generation_id: Uuid,
    /// Pre-choice stable `GameState` to restore on cancel or apply failure.
    pub checkpoint: GameState,
    /// The choice id the player picked (`OPENING_CHOICE_ID` for the opening,
    /// `FREE_ACTION_CHOICE_ID` for a free-text action).
    pub player_choice_id: String,
    /// Turn counter at request time; the accepted turn becomes `requested_at_turn + 1`.
    pub requested_at_turn: u32,
    /// The parsed free-text action, when this generation originated from a
    /// [`EngineCommand::SubmitFreeAction`]. `None` for choices and the opening.
    /// Carried through to the accepted turn's `HistoryEntry.player_action` and
    /// into the prompt (with the player-sovereignty clause).
    pub player_action: Option<ParsedAction>,
    /// (2-stage path) The Director's validated plan, set by
    /// [`EngineCommand::AcceptDirectorPlan`] between the Director and Writer
    /// calls. Always `None` on the MVP single-call path. `None` between
    /// [`EngineCommand::SubmitChoice`] and `AcceptDirectorPlan` on the 2-stage
    /// path.
    pub validated_plan: Option<Box<ValidatedPlan>>,
    /// `true` only for an internal choice refresh after an already accepted
    /// turn. Its response replaces choices but never applies narration/patch.
    pub choice_refresh: bool,
    /// Bounded automatic attempt number for choice-only refreshes. Ordinary
    /// turn generations use zero; refreshes use one and may retry once.
    pub choice_refresh_attempt: u8,
    /// Choice sets rejected during this refresh cycle. A retry receives and
    /// validates against them so it cannot repeat the first failed rewrite.
    pub choice_refresh_rejected: Vec<story_model::Choice>,
    /// Present during an engine-owned narration repair (at most two automatic
    /// attempts). The single-pass variant retains the first draft as the
    /// authority for choices, patch, and summary; the Writer variant retains
    /// only the rejected prose because its Director plan is already
    /// authoritative.
    pub narration_repair: Option<NarrationRepair>,
    /// Present while an EN-first draft waits for its Korean translation
    /// ([`NarrationLanguage::EnTranslate`] only). A phase marker exactly like
    /// [`Self::narration_repair`]: the stashed draft plus the engine-authored
    /// [`story_model::TranslationRequest`] the host should execute. Nothing
    /// commits while this is set — the accept path re-runs once the host feeds
    /// back [`EngineCommand::AcceptTranslation`] or
    /// [`EngineCommand::TranslationFailed`].
    pub awaiting_translation: Option<Box<AwaitingTranslation>>,
    /// `Some` only for the side-generation family
    /// ([`SideGenerationKind::Continue`] / [`SideGenerationKind::Suggest`] /
    /// [`SideGenerationKind::Scene`]). Side generations force the
    /// single-pass request path and are accepted narration-only
    /// ([`Self::choice_refresh`] and quality repair stay unused for them).
    pub side_kind: Option<SideGenerationKind>,
    /// Request-time lorebook activation batch for `requested_at_turn + 1`,
    /// recorded by the same scan that built the prompt. Accept re-applies it
    /// onto the committed state (the checkpoint predates the recording, so
    /// without the carry the batch was dropped and sticky/cooldown timers
    /// silently reset every turn); cancel and failure paths drop it, so a
    /// turn that never committed never feeds the timers.
    pub lorebook_activations: Vec<story_model::LorebookActivation>,
}

/// State retained while a rejected narration is rewritten (up to two automatic
/// attempts). `attempt` is 1-based.
#[derive(Clone, Debug)]
pub enum NarrationRepair {
    SinglePass {
        authoritative: Box<GeneratedTurnDraft>,
        attempt: u8,
    },
    Writer {
        rejected_narration: String,
        attempt: u8,
    },
}

/// The stashed EN-first draft plus the translation prompt the engine built for
/// it. Carried on [`PendingGeneration::awaiting_translation`] between the
/// interception and the host's translation callback. The request is authored
/// once at interception time so the host executes exactly what the engine
/// intended (proper-noun list frozen to the pre-choice state).
#[derive(Clone, Debug)]
pub struct AwaitingTranslation {
    /// The untranslated draft (English narration, `narration_source_en` still
    /// `None`). Restored verbatim by [`EngineCommand::AcceptTranslation`] /
    /// [`EngineCommand::TranslationFailed`].
    pub draft: GeneratedTurnDraft,
    /// The engine-authored translation prompt for `draft.narration`.
    pub request: story_model::TranslationRequest,
}

impl NarrationRepair {
    /// 1-based automatic repair attempt number.
    pub fn attempt(&self) -> u8 {
        match self {
            Self::SinglePass { attempt, .. } | Self::Writer { attempt, .. } => *attempt,
        }
    }
}

/// Maximum automatic narration-repair attempts before surfacing a recoverable
/// quality overlay.
const MAX_NARRATION_REPAIR_ATTEMPTS: u8 = 2;

/// Purpose discriminator for the side-generation family
/// ([`EngineCommand::ContinueNarration`] / [`EngineCommand::SuggestAction`] /
/// [`EngineCommand::GroupScene`]). All ride the single-pass
/// [`EngineEffect::RequestGeneration`] machinery (never the 2-stage
/// Director→Writer path) and are accepted narration-only; the kind decides
/// what the accepted narration does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SideGenerationKind {
    /// Append the accepted narration to the last committed turn's narration.
    /// No new turn, no checkpoint push; choices and state stay as-is.
    Continue,
    /// Store the accepted narration (one suggested player action sentence)
    /// on the engine state for the host to collect. Game state untouched.
    Suggest,
    /// Append a cast group-conversation scene bit to the last committed
    /// turn's narration. Shares the continue accept path exactly: choices
    /// and the state patch are discarded, so a scene never moves the
    /// relationship meters.
    Scene,
}

/// The result of [`reduce`]: a new state, the effects the host should perform,
/// and a field-level audit trail.
#[derive(Clone, Debug)]
pub struct Transition {
    /// The post-command engine state.
    pub state: EngineState,
    /// Side-effects to interpret (request a generation, publish a view, ...).
    pub effects: Vec<EngineEffect>,
    /// Field-level change-log entries produced this command (empty unless the
    /// command applied a patch).
    pub audit: Vec<StateChangeLog>,
}

impl Transition {
    fn identity(state: EngineState) -> Self {
        Self {
            state,
            effects: Vec::new(),
            audit: Vec::new(),
        }
    }
}

impl EngineState {
    /// Build the initial engine state for `pack`: fresh `GameState` derived
    /// from `pack.metadata.initial_state` + characters, no pending generation.
    ///
    /// The host then issues [`EngineCommand::StartNewGame`] via [`reduce`] to
    /// request the opening turn's choices.
    pub fn initial(pack: &StoryPack) -> Self {
        Self {
            game: build_initial_game_state(pack),
            pack_metadata: pack.metadata.clone(),
            pending: None,
            retry_pending: None,
            lineage: Vec::new(),
            checkpoints: Vec::new(),
            audit_tail: Vec::new(),
            autosave_on_accept: true,
            use_director_writer: false,
            narration_language: NarrationLanguage::Ko,
            lorebook_override: None,
            suggested_action: None,
            variant_pool: BTreeMap::new(),
            current_variants: None,
            truncation: TruncationStatus::None,
            empty_side_result: false,
            quality_pressure: 0,
            last_narration_quality: None,
        }
    }

    /// Collect the pending suggested player action, if any. Reading clears
    /// it: the next suggestion must overwrite the buffer, not stack onto a
    /// stale one.
    pub fn take_suggested_action(&mut self) -> Option<String> {
        self.suggested_action.take()
    }

    /// Assemble the pure-data [`SavePayload`] snapshot of this engine state.
    ///
    /// Mirrors `game.memories` / `game.history` into the payload's top-level
    /// mirrors (forward-compat with the W9 memory selector), includes the
    /// bounded `audit_tail`, and serializes the undo ring into
    /// `SavePayload::undo_stack` so a resumed game can `u` right after load.
    /// **Pure**: no FS, no UI, no HTTP — the host wraps this in a
    /// `SaveEnvelope` and hands it to `SaveStore::save`.
    pub fn snapshot_payload(&self) -> SavePayload {
        SavePayload {
            memories: self.game.memories.clone(),
            history: self.game.history.clone(),
            audit_tail: self.audit_tail.clone(),
            stable_state: self.game.clone(),
            undo_stack: self
                .checkpoints
                .iter()
                .map(|checkpoint| checkpoint.game.clone())
                .collect(),
        }
    }

    /// Restore a stable, checksum-verified save payload for `pack`.
    ///
    /// Pending provider work is intentionally never persisted, so a resumed
    /// game always opens at a committed turn. The payload's top-level history
    /// and memories are the portable mirrors used on disk and become the
    /// authoritative display history after restore. The payload's undo ring
    /// (when present — old saves have none) rebuilds the in-memory rewind
    /// ring with fresh checkpoint ids; the 8-entry bound is re-enforced here
    /// so hand-edited saves cannot grow it.
    pub fn from_snapshot_payload(pack: &StoryPack, payload: SavePayload) -> Self {
        let mut game = payload.stable_state;
        game.memories = payload.memories;
        game.history = payload.history;
        let ring_start = payload.undo_stack.len().saturating_sub(CHECKPOINT_RING);
        let checkpoints = payload.undo_stack[ring_start..]
            .iter()
            .map(|snapshot| Checkpoint {
                id: Uuid::new_v4(),
                game: snapshot.clone(),
            })
            .collect();
        Self {
            game,
            pack_metadata: pack.metadata.clone(),
            pending: None,
            retry_pending: None,
            lineage: Vec::new(),
            checkpoints,
            audit_tail: payload.audit_tail,
            autosave_on_accept: true,
            use_director_writer: false,
            narration_language: NarrationLanguage::Ko,
            lorebook_override: None,
            suggested_action: None,
            variant_pool: BTreeMap::new(),
            current_variants: None,
            truncation: TruncationStatus::None,
            empty_side_result: false,
            quality_pressure: 0,
            last_narration_quality: None,
        }
    }
}

// ---------------------------------------------------------------------------
// reduce
// ---------------------------------------------------------------------------

/// Apply one command to the engine, returning the described [`Transition`].
///
/// Pure: performs no provider calls, no FS writes, no UI. The host interprets
/// [`EngineEffect::RequestGeneration`] by calling the provider and feeding the
/// result back as [`EngineCommand::AcceptGeneration`].
pub fn reduce(
    state: &EngineState,
    cmd: EngineCommand,
    pack: &StoryPack,
) -> Result<Transition, CoreError> {
    // Lorebook hot-replace: a session override installed by SetLorebookEntries
    // applies to every prompt build and activation ledger write. StartNewGame
    // is excluded because it clears the override while rebuilding state, so
    // the opening must match against pack canon.
    let effective_pack = if matches!(cmd, EngineCommand::StartNewGame) {
        std::borrow::Cow::Borrowed(pack)
    } else {
        override_lorebook(pack, state)
    };
    let pack = &*effective_pack;
    let mut transition = match cmd {
        EngineCommand::StartNewGame => reduce_start_new_game(state, pack),
        EngineCommand::SubmitChoice { choice_id } => {
            if state.use_director_writer {
                reduce_submit_choice_director(state, pack, choice_id)
            } else {
                reduce_submit_choice(state, pack, choice_id)
            }
        }
        EngineCommand::SubmitFreeAction { action } => {
            if state.use_director_writer {
                reduce_submit_free_action_director(state, pack, *action)
            } else {
                reduce_submit_free_action(state, pack, *action)
            }
        }
        EngineCommand::AcceptGeneration { draft } => reduce_accept(state, pack, *draft),
        EngineCommand::AcceptTranslation {
            generation_id,
            text,
        } => reduce_accept_translation(state, pack, generation_id, text),
        EngineCommand::TranslationFailed {
            generation_id,
            reason,
        } => reduce_translation_failed(state, pack, generation_id, reason),
        EngineCommand::ProviderFailed {
            generation_id,
            error,
        } => Ok(reduce_provider_failed(state, pack, generation_id, error)),
        EngineCommand::AcceptDirectorPlan {
            generation_id,
            plan,
        } => reduce_accept_director_plan(state, pack, generation_id, *plan),
        EngineCommand::AcceptWriterFinish { finish } => {
            reduce_accept_writer_finish(state, pack, *finish)
        }
        EngineCommand::RegenerateCurrentTurn => Ok(reduce_regenerate(state, pack)),
        EngineCommand::RegenerateChoices => Ok(reduce_choice_refresh(state, pack)),
        EngineCommand::RestoreCheckpoint { checkpoint_id } => {
            Ok(reduce_restore_checkpoint(state, pack, checkpoint_id))
        }
        EngineCommand::CancelGeneration { generation_id } => {
            Ok(reduce_cancel(state, pack, generation_id))
        }
        EngineCommand::FallbackToSinglePass { generation_id } => {
            Ok(reduce_fallback_to_single_pass(state, pack, generation_id))
        }
        EngineCommand::ContinueNarration => Ok(reduce_continue_narration(state, pack)),
        EngineCommand::SuggestAction => Ok(reduce_suggest_action(state, pack)),
        EngineCommand::GroupScene => Ok(reduce_group_scene(state, pack)),
        EngineCommand::SetLorebookEntries { entries } => {
            Ok(reduce_set_lorebook_entries(state, entries))
        }
        EngineCommand::CycleTurnVariant { delta } => {
            Ok(reduce_cycle_turn_variant(state, pack, delta))
        }
        EngineCommand::EditHistoryNarration {
            entry_id,
            narration,
        } => Ok(reduce_edit_history_narration(
            state, pack, entry_id, narration,
        )),
        EngineCommand::DeleteHistoryFrom { entry_id } => {
            Ok(reduce_delete_history_from(state, pack, entry_id))
        }
        EngineCommand::SetTurnMedia {
            entry_id,
            generation_id,
            media,
        } => reduce_set_turn_media(state, pack, entry_id, generation_id, media),
        EngineCommand::DismissError => Ok(reduce_dismiss_error(state, pack)),
        EngineCommand::Quit => Ok(Transition::identity(clone_state(state))),
    }?;
    record_lorebook_activations(pack, &mut transition);
    Ok(transition)
}

/// Borrow `pack` with the session lorebook entries replaced by
/// [`EngineState::lorebook_override`] when one is installed. Book-level
/// settings (scan depth, budget, recursion switch) stay with the pack.
fn override_lorebook<'a>(
    pack: &'a StoryPack,
    state: &EngineState,
) -> std::borrow::Cow<'a, StoryPack> {
    match &state.lorebook_override {
        None => std::borrow::Cow::Borrowed(pack),
        Some(entries) => {
            let mut patched = pack.clone();
            patched.lorebook.entries = entries.clone();
            std::borrow::Cow::Owned(patched)
        }
    }
}

/// Record this turn's lorebook activations on the game state so sticky and
/// cooldown timers can be evaluated deterministically on later turns. Runs
/// only for genuine turn-start requests — choice-refresh repairs, the Writer
/// stage of an already-recorded turn, and side generations (continue/suggest
/// never open a turn) are skipped.
fn record_lorebook_activations(pack: &StoryPack, transition: &mut Transition) {
    if pack.lorebook.is_empty() {
        return;
    }
    let starts_turn = transition.effects.iter().any(|effect| {
        matches!(
            effect,
            EngineEffect::RequestGeneration { .. } | EngineEffect::RequestDirector { .. }
        )
    }) && !transition
        .state
        .pending
        .as_ref()
        .is_some_and(|pending| pending.choice_refresh || pending.side_kind.is_some());
    if !starts_turn {
        return;
    }
    let state = &transition.state;
    let upcoming = state
        .pending
        .as_ref()
        .map_or(state.game.turn + 1, |pending| pending.requested_at_turn + 1);
    let selected = crate::lorebook::select_lore(
        pack,
        &state.game,
        &state.game.history,
        state
            .pending
            .as_ref()
            .and_then(|pending| pending.player_action.as_ref()),
        None,
    );
    // Every entry visible this turn (constants included) lands in the ledger.
    let mut batch: Vec<story_model::LorebookActivation> = selected
        .stable_before
        .iter()
        .chain(selected.stable_after.iter())
        .chain(selected.triggered.iter())
        .map(|entry| story_model::LorebookActivation {
            turn: upcoming,
            entry_id: entry.id.clone(),
        })
        .collect();
    if batch.is_empty() {
        return;
    }
    batch.sort_by(|a, b| a.entry_id.cmp(&b.entry_id));
    let game = &mut transition.state.game;
    // One batch per turn: a re-request of the same turn replaces its entries.
    game.lorebook_activations
        .retain(|record| record.turn != upcoming);
    game.lorebook_activations.extend(batch.iter().cloned());
    game.lorebook_activations.sort_by_key(|record| record.turn);
    if game.lorebook_activations.len() > story_model::LOREBOOK_LEDGER_CAP {
        let excess = game.lorebook_activations.len() - story_model::LOREBOOK_LEDGER_CAP;
        game.lorebook_activations.drain(0..excess);
    }
    // The batch rides the pending generation so the accept path can re-apply
    // it: the committed game is rebuilt from the pre-recording checkpoint
    // (see `apply_lorebook_delta`).
    if let Some(pending) = transition.state.pending.as_mut() {
        pending.lorebook_activations = batch;
    }
}

fn reduce_start_new_game(state: &EngineState, pack: &StoryPack) -> Result<Transition, CoreError> {
    let mut game = build_initial_game_state(pack);
    game.stable_generation_id = None;
    let generation_id = Uuid::new_v4();
    let pending = PendingGeneration {
        generation_id,
        checkpoint: game.clone(),
        player_choice_id: OPENING_CHOICE_ID.to_string(),
        requested_at_turn: game.turn,
        player_action: None,
        validated_plan: None,
        choice_refresh: false,
        choice_refresh_attempt: 0,
        choice_refresh_rejected: Vec::new(),
        narration_repair: None,
        awaiting_translation: None,
        side_kind: None,
        lorebook_activations: Vec::new(),
    };
    let mut next = clone_state(state);
    next.game = game;
    next.pack_metadata = pack.metadata.clone();
    next.pending = Some(pending.clone());
    next.retry_pending = None;
    next.lineage = vec![generation_id];
    // A fresh game must not offer undos into the previous playthrough, even
    // in-memory: clear the rewind ring.
    next.checkpoints = Vec::new();
    // Pack canon again: a session lorebook edit belongs to the session that
    // made it, and a stale suggestion must not survive a restart.
    next.lorebook_override = None;
    next.suggested_action = None;
    // Variants belong to the session that generated them: a fresh game starts
    // with no cycling candidates.
    next.variant_pool = BTreeMap::new();
    next.current_variants = None;
    // A fresh game retires any per-turn badges from the previous session.
    next.truncation = TruncationStatus::None;
    next.empty_side_result = false;
    next.quality_pressure = 0;
    next.last_narration_quality = None;

    let loading_view = build_view(&next, pack, Some(&pending), None);
    let effects = if state.use_director_writer {
        // 2-stage path: plan the opening with the Director and narrate it with
        // the Writer, so the configured Writer model renders the first scene
        // too (consistent with every subsequent turn).
        let request = build_director_request(generation_id, pack, &next.game, None, None);
        vec![
            EngineEffect::RequestDirector {
                generation_id,
                request,
            },
            EngineEffect::PublishView(Box::new(loading_view)),
        ]
    } else {
        let request = build_turn_request(
            generation_id,
            pack,
            &next.game,
            None,
            None,
            next.narration_language,
        );
        vec![
            EngineEffect::RequestGeneration {
                generation_id,
                request,
            },
            EngineEffect::PublishView(Box::new(loading_view)),
        ]
    };
    Ok(Transition {
        state: next,
        effects,
        audit: Vec::new(),
    })
}

fn reduce_submit_choice(
    state: &EngineState,
    pack: &StoryPack,
    choice_id: String,
) -> Result<Transition, CoreError> {
    if state.pending.is_some() {
        return Err(CoreError::invalid_command(
            ENGINE_GENERATION_IN_FLIGHT,
            "a generation is already in flight; cancel it before submitting another choice",
        ));
    }
    // Validate the choice id against the most recent turn's offered choices.
    let last_entry =
        state.game.history.last().ok_or_else(|| {
            CoreError::invalid_command(ENGINE_NO_CHOICES, "no choices available yet")
        })?;
    let Some(selected_choice) = last_entry.choices.iter().find(|c| c.id == choice_id) else {
        return Err(CoreError::invalid_command(
            ENGINE_UNKNOWN_CHOICE,
            format!("unknown choice id: {choice_id}"),
        ));
    };

    let generation_id = Uuid::new_v4();
    let pending = PendingGeneration {
        generation_id,
        checkpoint: state.game.clone(),
        player_choice_id: choice_id,
        requested_at_turn: state.game.turn,
        player_action: None,
        validated_plan: None,
        choice_refresh: false,
        choice_refresh_attempt: 0,
        choice_refresh_rejected: Vec::new(),
        narration_repair: None,
        awaiting_translation: None,
        side_kind: None,
        lorebook_activations: Vec::new(),
    };
    let request = build_turn_request(
        generation_id,
        pack,
        &state.game,
        None,
        Some(selected_choice),
        state.narration_language,
    );

    let mut next = clone_state(state);
    next.pending = Some(pending.clone());
    next.retry_pending = None;
    next.lineage = vec![generation_id];
    // A new regular turn retires the previous turn's truncation badge and any
    // stale side-result flag: the displayed prose they described is about to
    // be replaced.
    next.truncation = TruncationStatus::None;
    next.empty_side_result = false;

    let loading_view = build_view(&next, pack, Some(&pending), None);
    let effects = vec![
        EngineEffect::RequestGeneration {
            generation_id,
            request,
        },
        EngineEffect::PublishView(Box::new(loading_view)),
    ];
    Ok(Transition {
        state: next,
        effects,
        audit: Vec::new(),
    })
}

/// Handle [`EngineCommand::SubmitFreeAction`]. Like [`reduce_submit_choice`]
/// but the request's prompt carries the parsed action + the player-sovereignty
/// clause, and the accepted turn's `HistoryEntry.player_action` is populated.
fn reduce_submit_free_action(
    state: &EngineState,
    pack: &StoryPack,
    action: ParsedAction,
) -> Result<Transition, CoreError> {
    if state.pending.is_some() {
        return Err(CoreError::invalid_command(
            ENGINE_GENERATION_IN_FLIGHT,
            "a generation is already in flight; cancel it before submitting a free action",
        ));
    }

    let generation_id = Uuid::new_v4();
    let pending = PendingGeneration {
        generation_id,
        checkpoint: state.game.clone(),
        player_choice_id: FREE_ACTION_CHOICE_ID.to_string(),
        requested_at_turn: state.game.turn,
        player_action: Some(action.clone()),
        validated_plan: None,
        choice_refresh: false,
        choice_refresh_attempt: 0,
        choice_refresh_rejected: Vec::new(),
        narration_repair: None,
        awaiting_translation: None,
        side_kind: None,
        lorebook_activations: Vec::new(),
    };
    let request = build_turn_request(
        generation_id,
        pack,
        &state.game,
        Some(&action),
        None,
        state.narration_language,
    );

    let mut next = clone_state(state);
    next.pending = Some(pending.clone());
    next.retry_pending = None;
    next.lineage = vec![generation_id];
    // Same discipline as SubmitChoice: a new regular turn retires the stale
    // per-turn badges.
    next.truncation = TruncationStatus::None;
    next.empty_side_result = false;

    let loading_view = build_view(&next, pack, Some(&pending), None);
    let effects = vec![
        EngineEffect::RequestGeneration {
            generation_id,
            request,
        },
        EngineEffect::PublishView(Box::new(loading_view)),
    ];
    Ok(Transition {
        state: next,
        effects,
        audit: Vec::new(),
    })
}

/// Handle [`EngineCommand::RegenerateCurrentTurn`]. Cancels the in-flight
/// generation and re-requests from the SAME checkpoint with a fresh
/// `generation_id`; the new id is appended to `lineage`. The committed stable
/// state and history are NOT touched. No-op when nothing is pending.
fn reduce_regenerate(state: &EngineState, pack: &StoryPack) -> Transition {
    let Some(pending) = state.pending.as_ref().or(state.retry_pending.as_ref()) else {
        return Transition::identity(clone_state(state));
    };
    let generation_id = Uuid::new_v4();
    let new_pending = PendingGeneration {
        generation_id,
        checkpoint: pending.checkpoint.clone(),
        player_choice_id: pending.player_choice_id.clone(),
        requested_at_turn: pending.requested_at_turn,
        player_action: pending.player_action.clone(),
        // Regenerate always tears down any in-flight 2-stage plan: the fresh
        // generation id is for the MVP single-call path, and even on the
        // 2-stage path the host will re-issue a new Director request.
        validated_plan: None,
        choice_refresh: pending.choice_refresh,
        choice_refresh_attempt: if pending.choice_refresh { 1 } else { 0 },
        choice_refresh_rejected: pending.choice_refresh_rejected.clone(),
        narration_repair: None,
        awaiting_translation: None,
        side_kind: pending.side_kind,
        lorebook_activations: pending.lorebook_activations.clone(),
    };
    let selected_choice = pending.checkpoint.history.last().and_then(|entry| {
        entry
            .choices
            .iter()
            .find(|choice| choice.id == pending.player_choice_id)
    });
    let mut next = clone_state(state);
    next.pending = Some(new_pending.clone());
    next.retry_pending = None;
    next.lineage.push(generation_id);

    let loading_view = build_view(&next, pack, Some(&new_pending), None);
    let request_effect = if let Some(kind) = pending.side_kind {
        // A side generation regenerates as the same side generation — never
        // as a full turn request.
        EngineEffect::RequestGeneration {
            generation_id,
            request: build_side_request(
                generation_id,
                pack,
                &pending.checkpoint,
                kind,
                state.narration_language,
            ),
        }
    } else if pending.choice_refresh {
        EngineEffect::RequestGeneration {
            generation_id,
            request: build_choice_refresh_request(
                generation_id,
                pack,
                &pending.checkpoint,
                None,
                &pending.choice_refresh_rejected,
            ),
        }
    } else if state.use_director_writer {
        let mut request = build_director_request(
            generation_id,
            pack,
            &pending.checkpoint,
            pending.player_action.as_ref(),
            selected_choice,
        );
        apply_quality_pressure_escape(
            &mut request.messages,
            &mut request.temperature,
            state.quality_pressure,
            &pending.checkpoint.history,
        );
        EngineEffect::RequestDirector {
            generation_id,
            request,
        }
    } else {
        let mut request = build_turn_request(
            generation_id,
            pack,
            &pending.checkpoint,
            pending.player_action.as_ref(),
            selected_choice,
            state.narration_language,
        );
        apply_quality_pressure_escape_with_penalties(
            &mut request.messages,
            &mut request.temperature,
            Some(&mut request.frequency_penalty),
            Some(&mut request.presence_penalty),
            state.quality_pressure,
            &pending.checkpoint.history,
        );
        EngineEffect::RequestGeneration {
            generation_id,
            request,
        }
    };
    let effects = vec![
        request_effect,
        EngineEffect::PublishView(Box::new(loading_view)),
    ];
    Transition {
        state: next,
        effects,
        audit: Vec::new(),
    }
}

/// Handle [`EngineCommand::RestoreCheckpoint`]. Rewinds `game` to the stored
/// checkpoint, clears any pending generation, and clears `lineage`. No-op when
/// `checkpoint_id` does not match a stored checkpoint.
fn reduce_restore_checkpoint(
    state: &EngineState,
    pack: &StoryPack,
    checkpoint_id: Uuid,
) -> Transition {
    let Some(cp) = state
        .checkpoints
        .iter()
        .find(|c| c.id == checkpoint_id)
        .cloned()
    else {
        return Transition::identity(clone_state(state));
    };
    let mut next = clone_state(state);
    // Variant pool seeding: the narration being discarded becomes a cycling
    // candidate when the player re-commits this turn. Only a genuine rewind
    // (strictly older target) removes a turn; same-turn restores (choice
    // refreshes) seed nothing.
    if cp.game.turn < next.game.turn
        && let Some(entry) = next.game.history.last()
    {
        let pool = next.variant_pool.entry(next.game.turn).or_default();
        pool.push(entry.narration.clone());
        if pool.len() > VARIANT_CAP {
            let excess = pool.len() - VARIANT_CAP;
            pool.drain(0..excess);
        }
    }
    next.current_variants = None;
    next.game = cp.game;
    next.pending = None;
    // A failed retry anchored to the pre-rewind state must not replay an old
    // turn on top of the rewound game.
    next.retry_pending = None;
    next.lineage = Vec::new();
    // The rewind replaces the displayed turn: the truncation badge and the
    // side-result flag described the discarded prose and must not drive the
    // host on the rewound state.
    next.truncation = TruncationStatus::None;
    next.empty_side_result = false;
    let view = build_view(&next, pack, None, None);
    let mut effects = vec![EngineEffect::PublishView(Box::new(view))];
    // Keep the autosave slot on the rewound state so quitting and resuming
    // does not resurrect the undone turn. Same gate as the accept path.
    if next.autosave_on_accept {
        effects.push(EngineEffect::PersistStableState {
            slot_id: AUTOSAVE_SLOT.to_string(),
            description: Some(format!("턴 {}", next.game.turn)),
        });
    }
    Transition {
        state: next,
        effects,
        audit: Vec::new(),
    }
}

fn reduce_accept(
    state: &EngineState,
    pack: &StoryPack,
    draft: GeneratedTurnDraft,
) -> Result<Transition, CoreError> {
    let Some(pending) = state.pending.as_ref() else {
        // Late discard: nothing pending. Identity transition, no effects.
        return Ok(Transition::identity(clone_state(state)));
    };
    if draft.generation_id != pending.generation_id {
        // Mismatched discard. Identity transition, no effects.
        return Ok(Transition::identity(clone_state(state)));
    }
    if pending.awaiting_translation.is_some() {
        // A duplicate AcceptGeneration while this generation's draft already
        // waits on its translation (e.g. a redelivered provider result): the
        // interception consumed the first draft, so a second one must not
        // overwrite the stash or fire another RequestTranslation. Identity,
        // exactly like the late/mismatched discards.
        return Ok(Transition::identity(clone_state(state)));
    }

    if pending.choice_refresh {
        return Ok(reduce_accept_choice_refresh(state, pack, pending, draft));
    }
    // EN-first interception: while the session narrates in English and
    // translates separately, NO untranslated model narration may reach a
    // HistoryEntry. Stash the draft and hand the host a translation request;
    // the gates and the commit only re-run once the translation lands (or is
    // declared failed). Choice refreshes are exempt — their narration field is
    // never used — and so is the Suggest side generation, a native-Korean
    // one-sentence UI hint that is never committed as prose.
    if intercepts_translation(state, pending, &draft) {
        return Ok(begin_awaiting_translation(state, pack, draft));
    }
    accept_resolved_draft(state, pack, pending, draft)
}

/// `true` when the EN-first pipeline must hold this draft for translation:
/// the session runs [`NarrationLanguage::EnTranslate`], the draft's narration
/// is untranslated (`narration_source_en` still `None`) and non-empty, and the
/// pending generation produces committed prose.
fn intercepts_translation(
    state: &EngineState,
    pending: &PendingGeneration,
    draft: &GeneratedTurnDraft,
) -> bool {
    state.narration_language == NarrationLanguage::EnTranslate
        && draft.narration_source_en.is_none()
        && !draft.narration.trim().is_empty()
        && pending
            .side_kind
            .is_none_or(|kind| !matches!(kind, SideGenerationKind::Suggest))
}

/// The accept path once the narration language is resolved: a native-Korean
/// draft, or an EN-first draft whose Korean translation already landed on it.
/// Split out of [`reduce_accept`] so the translation-callback reducers re-enter
/// the exact same accept flow (side dispatch, repair merge, patch, gates,
/// commit) the original draft would have taken.
fn accept_resolved_draft(
    state: &EngineState,
    pack: &StoryPack,
    pending: &PendingGeneration,
    draft: GeneratedTurnDraft,
) -> Result<Transition, CoreError> {
    // Side generations (continue/suggest) accept ONLY the narration field.
    // They bypass the quality gates, the patch, and the checkpoint push: the
    // committed turn was already valid when it was accepted.
    if let Some(kind) = pending.side_kind {
        return Ok(reduce_accept_side(
            state,
            pack,
            draft.narration,
            draft.narration_source_en,
            kind,
        ));
    }

    // A narration repair has no authority over choices/state/summary. Keep
    // those fields from the first, already-valid draft and use only the newly
    // generated prose (plus its usage accounting). `narration_source_en`
    // describes the CURRENT narration, so it rides with the incoming repair
    // draft, not the authoritative one — a fresh repair rewrote the prose in
    // English (source reset to `None`, interception fires again), while a
    // re-entered translated draft keeps its pairing.
    let mut accepted_draft = draft;
    let mut repair_was_distinct = true;
    if let Some(NarrationRepair::SinglePass { authoritative, .. }) = &pending.narration_repair {
        repair_was_distinct = crate::narration_quality::repair_is_distinct(
            &authoritative.narration,
            &accepted_draft.narration,
        );
        let narration = std::mem::take(&mut accepted_draft.narration);
        let source_en = accepted_draft.narration_source_en.take();
        let usage = accepted_draft.usage.take();
        accepted_draft = (**authoritative).clone();
        accepted_draft.generation_id = pending.generation_id;
        accepted_draft.narration = narration;
        accepted_draft.narration_source_en = source_en;
        accepted_draft.usage = usage;
    }

    // Matching generation: apply the proposed patch against the checkpoint.
    match apply_patch(
        &pending.checkpoint,
        &pack.rules,
        &accepted_draft.proposed_patch,
        accepted_draft.generation_id,
    ) {
        Ok(result) => {
            let mut quality = crate::narration_quality::assess_narration(
                &pending.checkpoint,
                &accepted_draft.narration,
                &accepted_draft.proposed_patch,
                Some(&accepted_draft.summary),
                pending.narration_repair.is_none(),
            );
            if !repair_was_distinct {
                quality
                    .issues
                    .push(crate::narration_quality::NarrationQualityIssue::UnchangedRepair);
            }
            if !quality.is_ok() {
                let current_attempt = pending
                    .narration_repair
                    .as_ref()
                    .map(NarrationRepair::attempt);
                match current_attempt {
                    None => {
                        return Ok(begin_single_pass_narration_repair(
                            state,
                            pack,
                            pending,
                            accepted_draft,
                            &quality,
                            1,
                        ));
                    }
                    Some(attempt)
                        if attempt < MAX_NARRATION_REPAIR_ATTEMPTS
                            && quality.blocks_commit_after_repair() =>
                    {
                        return Ok(begin_single_pass_narration_repair(
                            state,
                            pack,
                            pending,
                            accepted_draft,
                            &quality,
                            attempt + 1,
                        ));
                    }
                    Some(_) if quality.blocks_commit_after_repair() => {
                        // Repair budget spent on hard issues. Motif-only /
                        // stalled soft leftovers fall through and commit.
                        return Ok(narration_repair_failed(
                            state,
                            pack,
                            pending.generation_id,
                            quality,
                        ));
                    }
                    Some(_) => {
                        // Soft leftover after a repair attempt: accept.
                    }
                }
            }
            let choice_context = choice_quality_context(pending);
            let choice_quality = crate::choice_quality::assess_choices(
                &choice_context,
                &accepted_draft.choices,
                pack.default_choice_count() as usize,
                None,
            );
            let ending_resolved = result.ending.is_some();
            let (next, audit) =
                assemble_accepted_turn(state, pack, pending, accepted_draft.clone(), result);
            if !ending_resolved && !choice_quality.is_ok() {
                // Do not discard the accepted scene. Persist it, then ask for
                // one choice-only rewrite against the engine's dramatic brief.
                return Ok(begin_choice_refresh(&next, pack, &choice_quality));
            }
            let view = build_view(&next, pack, None, None);
            let mut effects = vec![EngineEffect::PublishView(Box::new(view))];
            // Autosave-on-accept (configurable; default on for MVP). The host
            // executes the effect by calling SaveStore::save.
            if next.autosave_on_accept {
                effects.push(EngineEffect::PersistStableState {
                    slot_id: AUTOSAVE_SLOT.to_string(),
                    description: Some(format!("턴 {}", next.game.turn)),
                });
            }
            Ok(Transition {
                state: next,
                effects,
                audit,
            })
        }
        Err(err) => {
            // Restore the checkpoint byte-identically; surface a recoverable
            // error. The committed stable state is never corrupted.
            let error_view = domain_error_view(&err);
            let mut restored = clone_state(state);
            restored.game = pending.checkpoint.clone();
            restored.pending = None;
            restored.retry_pending = Some(pending.clone());
            restored.lineage = Vec::new();
            let view = build_view(&restored, pack, None, Some(error_view.clone()));
            Ok(Transition {
                state: restored,
                effects: vec![
                    EngineEffect::ShowRecoverableError(error_view),
                    EngineEffect::PublishView(Box::new(view)),
                ],
                audit: Vec::new(),
            })
        }
    }
}

/// Stash an EN-first draft and describe the translation work for the host.
/// The pending generation keeps its id, checkpoint, lineage, and any repair
/// bookkeeping — only the phase marker
/// ([`PendingGeneration::awaiting_translation`]) is set, so cancel, failure,
/// and regenerate all keep working unchanged while a translation is in flight.
/// The translation work is emitted BOTH here (as
/// [`EngineEffect::RequestTranslation`], the same shape as the other request
/// effects) and on the stashed pending state
/// ([`PendingGeneration::awaiting_translation`]) so the host can re-derive
/// the work after any effect-list loss without rebuilding the prompt. The
/// view is republished so the loading overlay reflects the in-flight pass.
fn begin_awaiting_translation(
    state: &EngineState,
    pack: &StoryPack,
    draft: GeneratedTurnDraft,
) -> Transition {
    let request =
        crate::prompt_context::build_translation_request(pack, &state.game, &draft.narration);
    let mut next = clone_state(state);
    let mut generation_id = Uuid::nil();
    if let Some(p) = next.pending.as_mut() {
        generation_id = p.generation_id;
        p.awaiting_translation = Some(Box::new(AwaitingTranslation {
            draft,
            request: request.clone(),
        }));
    }
    let view = build_view(&next, pack, next.pending.as_ref(), None);
    Transition {
        state: next,
        effects: vec![
            EngineEffect::RequestTranslation {
                generation_id,
                request,
            },
            EngineEffect::PublishView(Box::new(view)),
        ],
        audit: Vec::new(),
    }
}

/// Handle [`EngineCommand::AcceptTranslation`]: the host's translation pass
/// completed. Restores the stashed draft, pairs the English original with the
/// Korean translation (`narration` = Korean, `narration_source_en` =
/// English), clears the phase marker, and re-enters the same accept path —
/// which now sees `narration_source_en` present and proceeds through the
/// normal gates. An empty/whitespace-only translation is routed to
/// [`reduce_translation_failed`] (degraded English commit — an empty
/// narration must never land). Unknown/mismatched ids and a missing stash are
/// silently discarded (identity), mirroring the
/// [`EngineCommand::AcceptGeneration`] guards.
fn reduce_accept_translation(
    state: &EngineState,
    pack: &StoryPack,
    generation_id: Uuid,
    text: String,
) -> Result<Transition, CoreError> {
    if text.trim().is_empty() {
        return reduce_translation_failed(
            state,
            pack,
            generation_id,
            "empty translation".to_string(),
        );
    }
    let Some((next, mut draft)) = restore_stashed_draft(state, generation_id) else {
        return Ok(Transition::identity(clone_state(state)));
    };
    draft.narration_source_en = Some(std::mem::take(&mut draft.narration));
    draft.narration = text;
    reduce_accept(&next, pack, draft)
}

/// Handle [`EngineCommand::TranslationFailed`]: the translation pass errored.
/// Intended graceful degradation — the turn still commits with the English
/// narration as-is (the Korean repetition heuristics compare against Korean
/// history and vacuously pass), the stash is cleared so nothing hangs, and the
/// degradation is recorded as an audit entry (`translation_degraded: …`) on
/// both the transition audit and the persisted audit tail — but ONLY when the
/// degraded turn actually committed (see below).
/// [`EngineState::quality_pressure`] is deliberately NOT bumped: the
/// generation itself was fine, and penalizing later regenerates for a
/// translation outage would double-punish the player.
fn reduce_translation_failed(
    state: &EngineState,
    pack: &StoryPack,
    generation_id: Uuid,
    reason: String,
) -> Result<Transition, CoreError> {
    let Some((next, draft)) = restore_stashed_draft(state, generation_id) else {
        return Ok(Transition::identity(clone_state(state)));
    };
    let side_kind = next.pending.as_ref().and_then(|p| p.side_kind);
    // Bypass the interception by construction: this draft is intentionally
    // unresolved (English narration, no source pairing).
    let mut transition = accept_resolved_draft(&next, pack, next.pending.as_ref().unwrap(), draft)?;
    // Audit only a turn that actually committed. The quality gates can route
    // the degraded English draft into a narration repair instead: that
    // transition still holds the uncommitted checkpoint plus a fresh
    // RequestGeneration, and the repair's own outcome re-enters this reducer
    // (or commits cleanly) — tagging now would audit a turn that never
    // existed. Error restores (patch failure, spent repair budget) likewise
    // commit nothing. Side generations commit by appending to the existing
    // last entry, so they count as committed when the pending cleared
    // without an error overlay.
    let degraded_committed = transition.state.game.history.len() > state.game.history.len()
        || (side_kind.is_some()
            && transition.state.pending.is_none()
            && !transition
                .effects
                .iter()
                .any(|effect| matches!(effect, EngineEffect::ShowRecoverableError(_))));
    if degraded_committed {
        let entry =
            translation_degradation_entry(generation_id, transition.state.game.turn, &reason);
        transition.state.audit_tail =
            extend_audit_tail(&transition.state.audit_tail, std::slice::from_ref(&entry));
        transition.audit.push(entry);
    }
    Ok(transition)
}

/// Shared guards for the translation callbacks: `Some((state_with_stash_
/// cleared, draft))` when `generation_id` matches a pending generation that is
/// actually holding a stashed draft; `None` for the late/mismatched/
/// nothing-to-translate discards.
fn restore_stashed_draft(
    state: &EngineState,
    generation_id: Uuid,
) -> Option<(EngineState, GeneratedTurnDraft)> {
    // Late discard (nothing pending), a mismatched id, and a duplicate
    // callback (no stash held for this generation) all return `None` — the
    // callers turn that into identity transitions.
    let pending = state.pending.as_ref()?;
    if pending.generation_id != generation_id {
        // Mismatched discard. Identity transition, no effects.
        return None;
    }
    let awaiting = pending.awaiting_translation.as_ref()?;
    let mut next = clone_state(state);
    let draft = awaiting.draft.clone();
    if let Some(p) = next.pending.as_mut() {
        p.awaiting_translation = None;
    }
    Some((next, draft))
}

/// One audit entry describing a committed-but-untranslated turn. The reason is
/// host-authored (already sanitized like every `ProviderFailed` message); it
/// is bounded here so a pathological string cannot bloat the audit tail.
/// Narration prose itself never appears (story-model's change-log hard rule).
fn translation_degradation_entry(generation_id: Uuid, turn: u32, reason: &str) -> StateChangeLog {
    let bounded: String = reason.chars().take(240).collect();
    StateChangeLog {
        id: Uuid::new_v4(),
        generation_id,
        turn,
        source: story_model::ChangeSource::Reducer,
        field_path: "narration.translation".to_string(),
        before: story_model::serde_json::Value::Null,
        proposed: story_model::serde_json::Value::String(format!(
            "translation_degraded: {bounded}"
        )),
        applied: None,
        decision: story_model::ChangeDecision::Deferred,
        rule_id: None,
        reason_code: Some("translation_degraded".to_string()),
    }
}

fn begin_single_pass_narration_repair(
    state: &EngineState,
    pack: &StoryPack,
    pending: &PendingGeneration,
    rejected: GeneratedTurnDraft,
    report: &crate::narration_quality::NarrationQualityReport,
    attempt: u8,
) -> Transition {
    let generation_id = Uuid::new_v4();
    let selected_choice = selected_choice_from_pending(pending);
    let mut request = build_turn_request(
        generation_id,
        pack,
        &pending.checkpoint,
        pending.player_action.as_ref(),
        selected_choice.as_ref(),
        state.narration_language,
    );
    // Keep the first draft's choices/patch/summary as authority across retries.
    let authoritative = match &pending.narration_repair {
        Some(NarrationRepair::SinglePass { authoritative, .. }) => (**authoritative).clone(),
        _ => rejected.clone(),
    };
    // The rejected assistant anchor must speak the language the repair will
    // rewrite in: for an already-translated draft (a gate rejection after
    // AcceptTranslation) the English source is the prose the model should see
    // and re-rewrite, not the Korean pairing.
    let rejected_anchor = rejected
        .narration_source_en
        .as_deref()
        .unwrap_or(&rejected.narration);
    let rejected_envelope = story_model::serde_json::json!({
        "narration": rejected_anchor,
        "choices": &authoritative.choices,
        "state_patch": &authoritative.proposed_patch,
        "summary": &authoritative.summary,
    });
    request.messages.push(story_model::ChatMessage {
        role: "assistant".to_string(),
        content: rejected_envelope.to_string(),
    });
    let repair_body = quality_repair_user_message(
        report,
        &pending.checkpoint.history,
        attempt,
        &pending.checkpoint,
        pack,
        state.narration_language == NarrationLanguage::EnTranslate,
    );
    let attempt_note = if attempt >= MAX_NARRATION_REPAIR_ATTEMPTS {
        "This is the final automatic repair attempt."
    } else {
        "A second automatic repair is available if this still hard-fails."
    };
    // EN-first sessions rewrite the rejected prose in English; the translation
    // interception fires again on the repaired draft before any gate re-runs.
    let rewrite_language = if state.narration_language == NarrationLanguage::EnTranslate {
        "English"
    } else {
        "Korean"
    };
    request.messages.push(story_model::ChatMessage {
        role: "user".to_string(),
        content: format!(
            "# Narration-only quality repair\n\
             {repair_body}\n\
             Return one complete valid JSON envelope. Rewrite `narration` from scratch in natural {rewrite_language}. \
             Preserve `choices`, `state_patch`, and `summary` exactly; the engine will ignore changes to them. \
             Do not explain the repair or mention these instructions. {attempt_note}"
        ),
    });
    if attempt >= 2 {
        bump_quality_escape_temperature(&mut request.temperature);
        request.frequency_penalty = Some(0.5);
        request.presence_penalty = Some(0.35);
    }

    let mut next = clone_state(state);
    let mut repaired_pending = pending.clone();
    repaired_pending.generation_id = generation_id;
    repaired_pending.narration_repair = Some(NarrationRepair::SinglePass {
        authoritative: Box::new(authoritative),
        attempt,
    });
    next.pending = Some(repaired_pending.clone());
    next.retry_pending = None;
    next.lineage.push(generation_id);
    let view = build_view(&next, pack, Some(&repaired_pending), None);
    Transition {
        state: next,
        effects: vec![
            EngineEffect::RequestGeneration {
                generation_id,
                request,
            },
            EngineEffect::PublishView(Box::new(view)),
        ],
        audit: Vec::new(),
    }
}

fn narration_repair_failed(
    state: &EngineState,
    pack: &StoryPack,
    generation_id: Uuid,
    quality: crate::narration_quality::NarrationQualityReport,
) -> Transition {
    let mut failed = reduce_provider_failed(
        state,
        pack,
        generation_id,
        DomainErrorView {
            code: "narration_quality_failed".to_string(),
            title_ko: "반복된 장면을 자동 수정하지 못했습니다".to_string(),
            message_ko: "본문이 최근 장면과 계속 겹치거나 전개가 정체되어 저장하지 않았습니다. 다시 생성을 시도할 수 있습니다."
                .to_string(),
            recoverable: true,
        },
    );
    failed.state.quality_pressure = failed.state.quality_pressure.saturating_add(1);
    failed.state.last_narration_quality = Some(quality);
    failed
}

/// Shared repair-instruction body. Attempt ≥1 appends the required lead;
/// attempt ≥2 adds the forced-beat escape hatch with banned motifs. When
/// `en_narration` is set (EN-first session), the instructions additionally
/// demand the rewrite itself in English.
fn quality_repair_user_message(
    report: &crate::narration_quality::NarrationQualityReport,
    history: &[HistoryEntry],
    attempt: u8,
    game: &GameState,
    pack: &StoryPack,
    en_narration: bool,
) -> String {
    let mut body = format!(
        "The engine rejected the narration for these reasons:\n- {}",
        report.repair_instructions(en_narration)
    );
    if attempt >= 1 {
        body.push_str(&format!(
            "\n# 필수 전진 (engine)\n{}\n금지: 최근과 같은 질문 유형(왜 불렀는지/왜 떠났는지/정해 두고 묻는지)을 다시 묻기.\n",
            crate::narrative::required_lead(game, pack)
        ));
    }
    if attempt >= 2 {
        body.push('\n');
        body.push_str(&forced_scene_advance_directive(
            history, report, attempt, game, pack,
        ));
    }
    body
}

fn forced_scene_advance_directive(
    history: &[HistoryEntry],
    report: &crate::narration_quality::NarrationQualityReport,
    pressure: u8,
    game: &GameState,
    pack: &StoryPack,
) -> String {
    let motifs = crate::narration_quality::recurring_motifs(history);
    let banned = if motifs.is_empty() {
        "(none extracted)".to_string()
    } else {
        motifs.join(", ")
    };
    let high_sim: Vec<String> = report
        .issues
        .iter()
        .filter_map(|issue| match issue {
            crate::narration_quality::NarrationQualityIssue::HighSimilarity { turn }
            | crate::narration_quality::NarrationQualityIssue::ExactDuplicate { turn } => {
                Some(turn.to_string())
            }
            _ => None,
        })
        .collect();
    let mut text = format!(
        "# 강제 장면 전진\n\
         Banned recurring motifs: {banned}\n\
         You MUST advance with a new observable beat (new info, physical change, or NPC question not used in the last two turns). Do not reuse banned phrases. Do not rewrite the same scene mood.\n\
         Pressure level: {pressure}\n\
         # 필수 전진 (engine)\n\
         {}\n\
         금지: 최근과 같은 질문 유형(왜 불렀는지/왜 떠났는지/정해 두고 묻는지)을 다시 묻기.",
        crate::narrative::required_lead(game, pack)
    );
    if !high_sim.is_empty() {
        text.push_str(&format!(
            "\nHighSimilarity/ExactDuplicate against turn(s): {}.",
            high_sim.join(", ")
        ));
    }
    text
}

fn bump_quality_escape_temperature(temperature: &mut f32) {
    *temperature = (*temperature + 0.15).min(1.15);
}

/// When regenerate runs under quality pressure, inject a forced-beat directive
/// and bump sampling temperature so the next draft is less likely to replay.
fn apply_quality_pressure_escape(
    messages: &mut Vec<story_model::ChatMessage>,
    temperature: &mut f32,
    quality_pressure: u8,
    history: &[HistoryEntry],
) {
    apply_quality_pressure_escape_with_penalties(
        messages,
        temperature,
        None,
        None,
        quality_pressure,
        history,
    );
}

/// Like [`apply_quality_pressure_escape`], optionally setting TurnRequest
/// frequency/presence penalties when regenerating under pressure.
fn apply_quality_pressure_escape_with_penalties(
    messages: &mut Vec<story_model::ChatMessage>,
    temperature: &mut f32,
    frequency_penalty: Option<&mut Option<f32>>,
    presence_penalty: Option<&mut Option<f32>>,
    quality_pressure: u8,
    history: &[HistoryEntry],
) {
    if quality_pressure == 0 {
        return;
    }
    let motifs = crate::narration_quality::recurring_motifs(history);
    let banned = if motifs.is_empty() {
        "(none extracted)".to_string()
    } else {
        motifs.join(", ")
    };
    messages.push(story_model::ChatMessage {
        role: "user".to_string(),
        content: format!(
            "# 강제 장면 전진\n\
             Banned recurring motifs: {banned}\n\
             You MUST advance with a new observable beat (new info, physical change, or NPC question not used in the last two turns). Do not reuse banned phrases. Do not rewrite the same scene mood.\n\
             Pressure level: {quality_pressure}"
        ),
    });
    bump_quality_escape_temperature(temperature);
    if let Some(slot) = frequency_penalty {
        *slot = Some(0.5);
    }
    if let Some(slot) = presence_penalty {
        *slot = Some(0.35);
    }
}

/// Begin a choice-only refresh from the already committed current turn. The
/// checkpoint is the stable state itself, so cancellation/failure cannot undo
/// the narration or the validated state patch that led here.
fn reduce_choice_refresh(state: &EngineState, pack: &StoryPack) -> Transition {
    if state.pending.is_some()
        || state
            .game
            .history
            .last()
            .is_none_or(|entry| entry.choices.is_empty())
    {
        return Transition::identity(clone_state(state));
    }
    let report = crate::choice_quality::assess_choices(
        &state.game,
        &state.game.history.last().unwrap().choices,
        pack.default_choice_count() as usize,
        None,
    );
    begin_choice_refresh(state, pack, &report)
}

fn begin_choice_refresh(
    state: &EngineState,
    pack: &StoryPack,
    report: &crate::choice_quality::ChoiceQualityReport,
) -> Transition {
    let generation_id = Uuid::new_v4();
    let pending = PendingGeneration {
        generation_id,
        checkpoint: state.game.clone(),
        player_choice_id: "__choice_refresh__".to_string(),
        requested_at_turn: state.game.turn,
        player_action: None,
        validated_plan: None,
        choice_refresh: true,
        choice_refresh_attempt: 1,
        choice_refresh_rejected: Vec::new(),
        narration_repair: None,
        awaiting_translation: None,
        side_kind: None,
        lorebook_activations: Vec::new(),
    };
    let request = build_choice_refresh_request(generation_id, pack, &state.game, Some(report), &[]);
    let mut next = clone_state(state);
    next.pending = Some(pending.clone());
    next.retry_pending = None;
    next.lineage = vec![generation_id];
    let view = build_view(&next, pack, Some(&pending), None);
    let mut effects = Vec::new();
    // A choice-only repair starts after the narration and state patch have
    // already been accepted. Persist that stable turn before the next network
    // request so a refresh failure or process exit cannot lose it.
    if next.autosave_on_accept {
        effects.push(EngineEffect::PersistStableState {
            slot_id: AUTOSAVE_SLOT.to_string(),
            description: Some(format!("턴 {} (선택지 갱신 전)", next.game.turn)),
        });
    }
    effects.extend([
        EngineEffect::RequestGeneration {
            generation_id,
            request,
        },
        EngineEffect::PublishView(Box::new(view)),
    ]);
    Transition {
        state: next,
        effects,
        audit: Vec::new(),
    }
}

fn reduce_accept_choice_refresh(
    state: &EngineState,
    pack: &StoryPack,
    pending: &PendingGeneration,
    mut draft: story_model::GeneratedTurnDraft,
) -> Transition {
    // Provider recovery verifies the JSON shape. The engine owns whether the
    // replacement is actually playable and interesting.
    // The compact refresh contract has fixed dramatic slots; risk is metadata
    // owned by those slots, not a reason to spend another model invocation.
    for (index, choice) in draft.choices.iter_mut().enumerate() {
        choice.risk = crate::choice_quality::risk_for_slot(&pending.checkpoint, pack, index);
    }
    let mut rejected_offers = pending
        .checkpoint
        .history
        .last()
        .map(|entry| entry.choices.clone())
        .unwrap_or_default();
    rejected_offers.extend(pending.choice_refresh_rejected.iter().cloned());
    let quality = crate::choice_quality::assess_choices(
        &pending.checkpoint,
        &draft.choices,
        pack.default_choice_count() as usize,
        Some(&rejected_offers),
    );
    if !quality.is_playable() {
        // One targeted retry is enough. Growing the rejected-offer pool across
        // three attempts made later attempts less likely to pass and delayed a
        // player even though the accepted scene and prior choices were valid.
        if pending.choice_refresh_attempt < 2 {
            return retry_choice_refresh(state, pack, pending, draft.choices, &quality);
        }
        return finish_choice_refresh_with_existing(state, pack, pending);
    }
    let mut next = clone_state(state);
    if let Some(entry) = next.game.history.last_mut() {
        entry.choices = draft.choices;
    }
    next.game.revision = next.game.revision.saturating_add(1);
    let refreshed_game = next.game.clone();
    upsert_current_checkpoint(&mut next.checkpoints, &refreshed_game);
    next.pending = None;
    next.retry_pending = None;
    next.lineage.clear();
    let view = build_view(&next, pack, None, None);
    let mut effects = vec![EngineEffect::PublishView(Box::new(view))];
    if next.autosave_on_accept {
        effects.push(EngineEffect::PersistStableState {
            slot_id: AUTOSAVE_SLOT.to_string(),
            description: Some(format!("턴 {} · 선택지 갱신", next.game.turn)),
        });
    }
    Transition {
        state: next,
        effects,
        audit: Vec::new(),
    }
}

fn finish_choice_refresh_with_existing(
    state: &EngineState,
    pack: &StoryPack,
    pending: &PendingGeneration,
) -> Transition {
    let mut next = clone_state(state);
    next.game = pending.checkpoint.clone();
    next.pending = None;
    next.retry_pending = None;
    next.lineage.clear();
    let view = build_view(&next, pack, None, None);
    Transition {
        state: next,
        effects: vec![EngineEffect::PublishView(Box::new(view))],
        audit: Vec::new(),
    }
}

fn retry_choice_refresh(
    state: &EngineState,
    pack: &StoryPack,
    pending: &PendingGeneration,
    rejected: Vec<story_model::Choice>,
    report: &crate::choice_quality::ChoiceQualityReport,
) -> Transition {
    let generation_id = Uuid::new_v4();
    let mut all_rejected = pending.choice_refresh_rejected.clone();
    all_rejected.extend(rejected);
    let mut retried = pending.clone();
    retried.generation_id = generation_id;
    retried.choice_refresh_attempt = pending.choice_refresh_attempt.saturating_add(1);
    retried.choice_refresh_rejected = all_rejected.clone();

    let request = build_choice_refresh_request(
        generation_id,
        pack,
        &pending.checkpoint,
        Some(report),
        &all_rejected,
    );
    let mut next = clone_state(state);
    next.pending = Some(retried.clone());
    next.retry_pending = None;
    next.lineage.push(generation_id);
    let view = build_view(&next, pack, Some(&retried), None);
    Transition {
        state: next,
        effects: vec![
            EngineEffect::RequestGeneration {
                generation_id,
                request,
            },
            EngineEffect::PublishView(Box::new(view)),
        ],
        audit: Vec::new(),
    }
}

fn reduce_provider_failed(
    state: &EngineState,
    pack: &StoryPack,
    generation_id: Uuid,
    error: DomainErrorView,
) -> Transition {
    let Some(pending) = state.pending.as_ref() else {
        return Transition::identity(clone_state(state));
    };
    if pending.generation_id != generation_id {
        return Transition::identity(clone_state(state));
    }

    let mut restored = clone_state(state);
    restored.game = pending.checkpoint.clone();
    restored.pending = None;
    restored.retry_pending = Some(pending.clone());
    restored.lineage.clear();
    let view = build_view(&restored, pack, None, Some(error.clone()));
    Transition {
        state: restored,
        effects: vec![
            EngineEffect::ShowRecoverableError(error),
            EngineEffect::PublishView(Box::new(view)),
        ],
        audit: Vec::new(),
    }
}

fn reduce_cancel(state: &EngineState, pack: &StoryPack, generation_id: Uuid) -> Transition {
    let Some(pending) = state.pending.as_ref() else {
        return Transition::identity(clone_state(state));
    };
    if pending.generation_id != generation_id {
        return Transition::identity(clone_state(state));
    }
    let mut restored = clone_state(state);
    restored.game = pending.checkpoint.clone();
    restored.pending = None;
    restored.retry_pending = None;
    restored.lineage = Vec::new();
    let view = build_view(&restored, pack, None, None);
    Transition {
        state: restored,
        effects: vec![EngineEffect::PublishView(Box::new(view))],
        audit: Vec::new(),
    }
}

/// Handle [`EngineCommand::FallbackToSinglePass`]: the Director stage could not
/// produce a plan, so re-issue the SAME turn (same `generation_id`, same
/// checkpoint) as a single-pass [`EngineEffect::RequestGeneration`]. This is the
/// graceful-degradation path that keeps a weak Director model from blocking the
/// player. The pending generation is left in place; the single-pass result is
/// fed back as [`EngineCommand::AcceptGeneration`]. If that also fails the host
/// surfaces a normal error (it only falls back on a Director failure, so there
/// is no fallback loop).
fn reduce_fallback_to_single_pass(
    state: &EngineState,
    pack: &StoryPack,
    generation_id: Uuid,
) -> Transition {
    let Some(pending) = state.pending.as_ref() else {
        return Transition::identity(clone_state(state));
    };
    if pending.generation_id != generation_id {
        return Transition::identity(clone_state(state));
    }
    // Side generations never emit a Director request, so a fallback for one
    // would be out of order; a full-turn rewrite would also corrupt their
    // narration-only accept contract.
    if pending.side_kind.is_some() {
        return Transition::identity(clone_state(state));
    }
    // Reuse the same generation_id so AcceptGeneration completes this turn.
    let request = build_turn_request(
        generation_id,
        pack,
        &pending.checkpoint,
        pending.player_action.as_ref(),
        None,
        state.narration_language,
    );
    let next = clone_state(state);
    // Keep pending (still in flight); the lineage already holds this id.
    let loading = next.pending.clone();
    let loading_view = build_view(&next, pack, loading.as_ref(), None);
    Transition {
        state: next,
        effects: vec![
            EngineEffect::RequestGeneration {
                generation_id,
                request,
            },
            EngineEffect::PublishView(Box::new(loading_view)),
        ],
        audit: Vec::new(),
    }
}

fn reduce_dismiss_error(state: &EngineState, pack: &StoryPack) -> Transition {
    let mut next = clone_state(state);
    next.retry_pending = None;
    let view = build_view(&next, pack, None, None);
    Transition {
        state: next,
        effects: vec![EngineEffect::PublishView(Box::new(view))],
        audit: Vec::new(),
    }
}

// ---------------------------------------------------------------------------
// side-generation family (continue / suggest) + lorebook hot-replace
// ---------------------------------------------------------------------------

/// Shared gate for the side-generation family: ignored while a generation is
/// in flight or an error overlay is up (`retry_pending` is the engine-side
/// marker of an undmissed error), exactly like the other player commands.
fn side_generation_blocked(state: &EngineState) -> bool {
    state.pending.is_some() || state.retry_pending.is_some()
}

/// Handle [`EngineCommand::ContinueNarration`]: request a continuation of the
/// last committed turn's narration. No new turn, no checkpoint push. A
/// continuation needs a committed turn to extend — with empty history
/// (opening not yet accepted) the command is a no-op.
fn reduce_continue_narration(state: &EngineState, pack: &StoryPack) -> Transition {
    if side_generation_blocked(state) || state.game.history.last().is_none() {
        return Transition::identity(clone_state(state));
    }
    begin_side_generation(state, pack, SideGenerationKind::Continue)
}

/// Handle [`EngineCommand::SuggestAction`]: request a one-sentence suggested
/// player action. Commits nothing; the response is stored for
/// [`EngineState::take_suggested_action`].
fn reduce_suggest_action(state: &EngineState, pack: &StoryPack) -> Transition {
    if side_generation_blocked(state) {
        return Transition::identity(clone_state(state));
    }
    begin_side_generation(state, pack, SideGenerationKind::Suggest)
}

/// Handle [`EngineCommand::GroupScene`]: request a cast group-conversation
/// scene bit attached to the last committed turn's narration. Like a
/// continuation it needs a committed turn to attach to — with empty history
/// (opening not yet accepted) the command is a no-op.
fn reduce_group_scene(state: &EngineState, pack: &StoryPack) -> Transition {
    if side_generation_blocked(state) || state.game.history.last().is_none() {
        return Transition::identity(clone_state(state));
    }
    begin_side_generation(state, pack, SideGenerationKind::Scene)
}

fn begin_side_generation(
    state: &EngineState,
    pack: &StoryPack,
    kind: SideGenerationKind,
) -> Transition {
    let generation_id = Uuid::new_v4();
    // The checkpoint IS the committed state, so cancel/failure restore it
    // byte-identically (same contract as a choice-only refresh).
    let pending = PendingGeneration {
        generation_id,
        checkpoint: state.game.clone(),
        player_choice_id: match kind {
            SideGenerationKind::Continue => CONTINUE_CHOICE_ID.to_string(),
            SideGenerationKind::Suggest => SUGGEST_CHOICE_ID.to_string(),
            SideGenerationKind::Scene => GROUP_SCENE_CHOICE_ID.to_string(),
        },
        requested_at_turn: state.game.turn,
        player_action: None,
        validated_plan: None,
        choice_refresh: false,
        choice_refresh_attempt: 0,
        choice_refresh_rejected: Vec::new(),
        narration_repair: None,
        awaiting_translation: None,
        side_kind: Some(kind),
        lorebook_activations: Vec::new(),
    };
    let request = build_side_request(
        generation_id,
        pack,
        &state.game,
        kind,
        state.narration_language,
    );
    let mut next = clone_state(state);
    next.pending = Some(pending.clone());
    next.retry_pending = None;
    next.lineage = vec![generation_id];
    let loading_view = build_view(&next, pack, Some(&pending), None);
    Transition {
        state: next,
        effects: vec![
            EngineEffect::RequestGeneration {
                generation_id,
                request,
            },
            EngineEffect::PublishView(Box::new(loading_view)),
        ],
        audit: Vec::new(),
    }
}

/// Accept a completed side generation. ONLY `narration` is consumed:
///
/// - Continue and Scene append it to the last committed turn's narration
///   (choices, state patch, turn counter, recent arc untouched), bump
///   `revision`, and refresh the current-turn checkpoint in the rewind ring
///   so the ring and the committed state never diverge. The autosave effect
///   fires like a normal accepted turn, so the extended prose is persisted.
///   A scene never changes relationship state — the draft's patch is
///   discarded by construction.
/// - Suggest stores the sentence for [`EngineState::take_suggested_action`];
///   game state is not touched at all.
///
/// `source_en` carries the English original of an EN-first side bit (already
/// translated into `narration`); it is appended to the target entry's
/// `narration_source_en` only when that entry already tracks an English
/// source, so a Korean-native turn never gains a spurious EN field.
fn reduce_accept_side(
    state: &EngineState,
    pack: &StoryPack,
    narration: String,
    source_en: Option<String>,
    kind: SideGenerationKind,
) -> Transition {
    let mut next = clone_state(state);
    next.pending = None;
    next.retry_pending = None;
    next.lineage.clear();
    let continuation = narration.trim().to_string();
    // An empty side result is no longer silently swallowed: state and turn
    // stay untouched and the flag tells the host to re-dispatch the same side
    // command once (and/or toast). The retry judgment stays host-driven — the
    // engine never re-dispatches on its own.
    next.empty_side_result = continuation.is_empty();
    let mut effects = Vec::new();
    match kind {
        SideGenerationKind::Continue | SideGenerationKind::Scene => {
            if let Some(entry) = next.game.history.last_mut()
                && !continuation.is_empty()
            {
                entry.narration.push_str("\n\n");
                entry.narration.push_str(&continuation);
                if let Some(en) = source_en.as_deref().filter(|en| !en.trim().is_empty())
                    && let Some(source) = entry.narration_source_en.as_mut()
                {
                    source.push_str("\n\n");
                    source.push_str(en);
                }
            }
            next.game.revision = next.game.revision.saturating_add(1);
            let extended = next.game.clone();
            // Keep the variant list aligned: the slot holding the displayed
            // narration now holds the extended prose, so cycling away and
            // back cannot silently revert a committed, autosaved extension.
            if let Some((turn, index, variants)) = &mut next.current_variants
                && *turn == extended.turn
                && let Some(displayed) = variants.get_mut(*index)
            {
                *displayed = extended
                    .history
                    .last()
                    .map(|entry| entry.narration.clone())
                    .unwrap_or_default();
            }
            // AC-8: the appended prose consumed the one auto-continue this
            // truncated turn allowed. Keep the badge visible (ManualOnly) so
            // the host cannot fire a second automatic continuation, while the
            // player still can continue by hand. An empty accept leaves the
            // status as-is — nothing was appended, the budget is unspent.
            if !continuation.is_empty() && next.truncation == TruncationStatus::Auto {
                next.truncation = TruncationStatus::ManualOnly;
            }
            // Same-identity upsert: no new rewind target, but the ring's
            // current-turn snapshot sees the extended narration.
            upsert_current_checkpoint(&mut next.checkpoints, &extended);
            let view = build_view(&next, pack, None, None);
            effects.push(EngineEffect::PublishView(Box::new(view)));
            if next.autosave_on_accept {
                effects.push(EngineEffect::PersistStableState {
                    slot_id: AUTOSAVE_SLOT.to_string(),
                    description: Some(format!("턴 {} (이어쓰기)", next.game.turn)),
                });
            }
        }
        SideGenerationKind::Suggest => {
            // One sentence, ready to drop into the host's input buffer.
            next.suggested_action = (!continuation.is_empty()).then_some(continuation);
            let view = build_view(&next, pack, None, None);
            effects.push(EngineEffect::PublishView(Box::new(view)));
        }
    }
    Transition {
        state: next,
        effects,
        audit: Vec::new(),
    }
}

/// Handle [`EngineCommand::SetLorebookEntries`]: install the session
/// override so the next turn matches against the new entries. The view does
/// not change, and nothing is written to the pack. Ignored while a
/// generation is in flight — the in-flight prompt already locked in the old
/// entries, and swapping mid-generation would desync the activation ledger.
fn reduce_set_lorebook_entries(
    state: &EngineState,
    entries: Vec<story_model::LorebookEntry>,
) -> Transition {
    if state.pending.is_some() {
        return Transition::identity(clone_state(state));
    }
    let mut next = clone_state(state);
    next.lorebook_override = Some(entries);
    Transition::identity(next)
}

/// Handle [`EngineCommand::EditHistoryNarration`]: replace one history
/// entry's narration prose. Post-commit only — identity while blocked,
/// when the id is unknown, or when the replacement is empty after trim.
/// Choices and applied patches stay put; if the edited entry is the last
/// committed turn, the active variant slot is rewritten so the badge and
/// the shown text stay aligned.
fn reduce_edit_history_narration(
    state: &EngineState,
    pack: &StoryPack,
    entry_id: Uuid,
    narration: String,
) -> Transition {
    if side_generation_blocked(state) {
        return Transition::identity(clone_state(state));
    }
    let trimmed = narration.trim();
    if trimmed.is_empty() {
        return Transition::identity(clone_state(state));
    }
    let Some(index) = state
        .game
        .history
        .iter()
        .position(|entry| entry.id == entry_id)
    else {
        return Transition::identity(clone_state(state));
    };
    let mut next = clone_state(state);
    let edited_turn = next.game.history[index].turn;
    next.game.history[index].narration = trimmed.to_string();
    // The edited prose has no English original anymore: a stale
    // `narration_source_en` would keep feeding EN-first prompts (and the
    // translation-repair anchor) text that no longer matches the narration.
    next.game.history[index].narration_source_en = None;
    invalidate_media(&mut next.game.history[index]);
    next.game.revision = next.game.revision.saturating_add(1);
    if edited_turn == next.game.turn
        && let Some((turn, slot, variants)) = next.current_variants.as_mut()
        && *turn == edited_turn
        && let Some(slot_text) = variants.get_mut(*slot)
    {
        *slot_text = trimmed.to_string();
    }
    let snapshot = next.game.clone();
    upsert_current_checkpoint(&mut next.checkpoints, &snapshot);
    let view = build_view(&next, pack, None, None);
    let mut effects = vec![EngineEffect::PublishView(Box::new(view))];
    if next.autosave_on_accept {
        effects.push(EngineEffect::PersistStableState {
            slot_id: AUTOSAVE_SLOT.to_string(),
            description: Some(format!("턴 {} (편집)", edited_turn)),
        });
    }
    Transition {
        state: next,
        effects,
        audit: Vec::new(),
    }
}

/// Handle [`EngineCommand::DeleteHistoryFrom`]: truncate from the selected
/// entry forward by restoring the ring checkpoint for `turn - 1`. Identity
/// when the opening turn is targeted, when the id is unknown, or when the
/// needed checkpoint has aged out of the ring.
fn reduce_delete_history_from(state: &EngineState, pack: &StoryPack, entry_id: Uuid) -> Transition {
    if side_generation_blocked(state) {
        return Transition::identity(clone_state(state));
    }
    let Some(entry) = state.game.history.iter().find(|entry| entry.id == entry_id) else {
        return Transition::identity(clone_state(state));
    };
    if entry.turn <= 1 {
        return Transition::identity(clone_state(state));
    }
    let target_turn = entry.turn - 1;
    let Some(checkpoint_id) = state
        .checkpoints
        .iter()
        .rev()
        .find(|checkpoint| checkpoint.game.turn == target_turn)
        .map(|checkpoint| checkpoint.id)
    else {
        return Transition::identity(clone_state(state));
    };
    reduce_restore_checkpoint(state, pack, checkpoint_id)
}

/// Handle [`EngineCommand::SetTurnMedia`]: record the cue list on the latest
/// committed turn. Post-commit only — identity while blocked, before the
/// first commit, and for any `entry_id` / `generation_id` other than the
/// latest entry's: a selection computed for a turn that was undone and
/// regenerated since arrives as a stale pair and must not land on the new
/// prose. The cues are validated against the entry's paragraph count and
/// stored in paragraph order, so one selection always serializes one way.
/// A list identical to what the entry already holds is not a change: nothing
/// is republished or persisted. `None → Some([])` IS a change — it turns
/// "not selected yet" into a recorded no-match the host must not search
/// again.
fn reduce_set_turn_media(
    state: &EngineState,
    pack: &StoryPack,
    entry_id: Uuid,
    generation_id: Uuid,
    mut media: Vec<MediaCue>,
) -> Result<Transition, CoreError> {
    if state.retry_pending.is_some() || state.pending.as_ref().is_some_and(|p| !p.choice_refresh) {
        return Ok(Transition::identity(clone_state(state)));
    }
    let Some(index) = state.game.history.len().checked_sub(1) else {
        return Ok(Transition::identity(clone_state(state)));
    };
    let entry = &state.game.history[index];
    if entry.id != entry_id || entry.generation_id != generation_id {
        return Ok(Transition::identity(clone_state(state)));
    }
    let paragraph_count = story_model::timeline::paragraphs(&entry.narration).len();
    story_model::timeline::validate_media(&media, paragraph_count).map_err(|violation| {
        CoreError::invalid_command(ENGINE_INVALID_MEDIA_CUE, violation.to_string())
    })?;
    media.sort_by_key(|cue| cue.paragraph);
    if entry.media.as_deref() == Some(media.as_slice()) {
        return Ok(Transition::identity(clone_state(state)));
    }
    let mut next = clone_state(state);
    next.game.history[index].media = Some(media);
    next.game.revision = next.game.revision.saturating_add(1);
    // Same-identity upsert as an edit: no new rewind target, but the ring's
    // (and the save payload's) current-turn snapshot must carry the cues.
    if let Some(refresh) = next.pending.as_mut() {
        refresh.checkpoint = next.game.clone();
    }
    upsert_current_checkpoint(&mut next.checkpoints, &next.game);
    let view = build_view(&next, pack, next.pending.as_ref(), None);
    let mut effects = vec![EngineEffect::PublishView(Box::new(view))];
    if next.autosave_on_accept {
        effects.push(EngineEffect::PersistStableState {
            slot_id: AUTOSAVE_SLOT.to_string(),
            description: Some(format!("턴 {} (미디어)", next.game.turn)),
        });
    }
    Ok(Transition {
        state: next,
        effects,
        audit: Vec::new(),
    })
}

/// Replace a turn's recorded cues with an empty list once its prose has been
/// replaced wholesale: the cues described text that no longer exists, and the
/// engine holds no catalog to search again. `None` (never selected) is left
/// alone so the host's automatic selection still applies to the new prose.
fn invalidate_media(entry: &mut HistoryEntry) {
    if entry.media.is_some() {
        entry.media = Some(Vec::new());
    }
}

/// Handle [`EngineCommand::CycleTurnVariant`]: rotate the last committed
/// turn's narration through its variant list (wrapping). Post-commit only —
/// identity while a generation is in flight or an error overlay is up, when
/// no variant list exists for the current turn, or when it holds a single
/// narration. Rotation mirrors the continue-accept discipline: revision
/// bump, current-turn ring snapshot upsert, and the autosave effect so the
/// shown variant is persisted.
fn reduce_cycle_turn_variant(state: &EngineState, pack: &StoryPack, delta: i32) -> Transition {
    if side_generation_blocked(state) {
        return Transition::identity(clone_state(state));
    }
    let Some((turn, index, variants)) = state.current_variants.as_ref() else {
        return Transition::identity(clone_state(state));
    };
    if *turn != state.game.turn || variants.len() <= 1 {
        return Transition::identity(clone_state(state));
    }
    let next_index =
        ((*index as i64) + i64::from(delta)).rem_euclid(variants.len() as i64) as usize;
    let mut next = clone_state(state);
    if let Some(entry) = next.game.history.last_mut() {
        // The swapped-in variant was never translated from (or paired with)
        // an English source — keep the stale pairing from feeding EN-first
        // prompts prose that no longer matches the displayed narration.
        entry.narration = variants[next_index].clone();
        entry.narration_source_en = None;
        invalidate_media(entry);
    }
    next.game.revision = next.game.revision.saturating_add(1);
    next.current_variants = Some((*turn, next_index, variants.clone()));
    let cycled = next.game.clone();
    upsert_current_checkpoint(&mut next.checkpoints, &cycled);
    let view = build_view(&next, pack, None, None);
    let mut effects = vec![EngineEffect::PublishView(Box::new(view))];
    if next.autosave_on_accept {
        effects.push(EngineEffect::PersistStableState {
            slot_id: AUTOSAVE_SLOT.to_string(),
            description: Some(format!("턴 {} (변형)", next.game.turn)),
        });
    }
    Transition {
        state: next,
        effects,
        audit: Vec::new(),
    }
}

/// Build the [`TurnRequest`] for a side generation. Single-pass only by
/// design — the 2-stage Director→Writer path is never combined with
/// continue/suggest — and shaped like a normal turn draft so the provider's
/// recovery parser keeps working; the engine discards everything but
/// `narration` on accept.
fn build_side_request(
    generation_id: Uuid,
    pack: &StoryPack,
    game: &GameState,
    kind: SideGenerationKind,
    narration_language: NarrationLanguage,
) -> TurnRequest {
    // Suggest stays on the native-Korean pipeline even in an EN-first session:
    // its one sentence is a UI hint shown in the input buffer, not committed
    // narration, and it is exempt from the translation interception.
    let language = match kind {
        SideGenerationKind::Suggest => NarrationLanguage::Ko,
        _ => narration_language,
    };
    let bundle = match kind {
        SideGenerationKind::Continue => {
            crate::prompt_context::build_continue_prompt(pack, game, &game.history, language)
        }
        SideGenerationKind::Suggest => {
            crate::prompt_context::build_suggest_prompt(pack, game, &game.history, language)
        }
        SideGenerationKind::Scene => {
            crate::prompt_context::build_group_scene_prompt(pack, game, &game.history, language)
        }
    };
    let messages = vec![
        story_model::ChatMessage {
            role: "system".to_string(),
            content: bundle.system,
        },
        story_model::ChatMessage {
            role: "user".to_string(),
            content: bundle.user,
        },
    ];
    TurnRequest {
        generation_id,
        messages,
        model: "mock".to_string(),
        temperature: 0.8,
        top_p: 0.95,
        top_k: 40,
        max_tokens: 2048,
        json_schema: Some(generated_turn_json_schema(
            pack.default_choice_count() as usize,
            &pack.rules,
            !pack.characters.is_empty(),
        )),
        frequency_penalty: None,
        presence_penalty: None,
    }
}

// ---------------------------------------------------------------------------
// optional 2-stage Director/Writer path (W10, ADR-005: off by default)
// ---------------------------------------------------------------------------

/// Like [`reduce_submit_choice`] but emits [`EngineEffect::RequestDirector`]
/// instead of [`EngineEffect::RequestGeneration`]. Used when
/// [`EngineState::use_director_writer`] is `true`.
fn reduce_submit_choice_director(
    state: &EngineState,
    pack: &StoryPack,
    choice_id: String,
) -> Result<Transition, CoreError> {
    if state.pending.is_some() {
        return Err(CoreError::invalid_command(
            ENGINE_GENERATION_IN_FLIGHT,
            "a generation is already in flight; cancel it before submitting another choice",
        ));
    }
    let last_entry =
        state.game.history.last().ok_or_else(|| {
            CoreError::invalid_command(ENGINE_NO_CHOICES, "no choices available yet")
        })?;
    let selected_choice = last_entry.choices.iter().find(|c| c.id == choice_id);
    if selected_choice.is_none() {
        return Err(CoreError::invalid_command(
            ENGINE_UNKNOWN_CHOICE,
            format!("unknown choice id: {choice_id}"),
        ));
    }

    let generation_id = Uuid::new_v4();
    let pending = PendingGeneration {
        generation_id,
        checkpoint: state.game.clone(),
        player_choice_id: choice_id,
        requested_at_turn: state.game.turn,
        player_action: None,
        validated_plan: None,
        choice_refresh: false,
        choice_refresh_attempt: 0,
        choice_refresh_rejected: Vec::new(),
        narration_repair: None,
        awaiting_translation: None,
        side_kind: None,
        lorebook_activations: Vec::new(),
    };
    let request = build_director_request(generation_id, pack, &state.game, None, selected_choice);

    let mut next = clone_state(state);
    next.pending = Some(pending.clone());
    next.retry_pending = None;
    next.lineage = vec![generation_id];
    // A new regular turn retires the previous turn's truncation badge and any
    // stale side-result flag (same as the single-pass SubmitChoice).
    next.truncation = TruncationStatus::None;
    next.empty_side_result = false;

    let loading_view = build_view(&next, pack, Some(&pending), None);
    let effects = vec![
        EngineEffect::RequestDirector {
            generation_id,
            request,
        },
        EngineEffect::PublishView(Box::new(loading_view)),
    ];
    Ok(Transition {
        state: next,
        effects,
        audit: Vec::new(),
    })
}

/// 2-stage variant of [`reduce_submit_free_action`].
fn reduce_submit_free_action_director(
    state: &EngineState,
    pack: &StoryPack,
    action: ParsedAction,
) -> Result<Transition, CoreError> {
    if state.pending.is_some() {
        return Err(CoreError::invalid_command(
            ENGINE_GENERATION_IN_FLIGHT,
            "a generation is already in flight; cancel it before submitting a free action",
        ));
    }

    let generation_id = Uuid::new_v4();
    let pending = PendingGeneration {
        generation_id,
        checkpoint: state.game.clone(),
        player_choice_id: FREE_ACTION_CHOICE_ID.to_string(),
        requested_at_turn: state.game.turn,
        player_action: Some(action.clone()),
        validated_plan: None,
        choice_refresh: false,
        choice_refresh_attempt: 0,
        choice_refresh_rejected: Vec::new(),
        narration_repair: None,
        awaiting_translation: None,
        side_kind: None,
        lorebook_activations: Vec::new(),
    };
    let request = build_director_request(generation_id, pack, &state.game, Some(&action), None);

    let mut next = clone_state(state);
    next.pending = Some(pending.clone());
    next.lineage = vec![generation_id];
    // Same discipline as SubmitChoice: a new regular turn retires the stale
    // per-turn badges.
    next.truncation = TruncationStatus::None;
    next.empty_side_result = false;

    let loading_view = build_view(&next, pack, Some(&pending), None);
    let effects = vec![
        EngineEffect::RequestDirector {
            generation_id,
            request,
        },
        EngineEffect::PublishView(Box::new(loading_view)),
    ];
    Ok(Transition {
        state: next,
        effects,
        audit: Vec::new(),
    })
}

/// Handle [`EngineCommand::AcceptDirectorPlan`] (2-stage path): validate +
/// dry-run; on success store the [`ValidatedPlan`] on the pending generation
/// and emit [`EngineEffect::RequestWriter`]; on rejection restore the
/// checkpoint and surface a recoverable error (the Writer is NEVER called).
fn reduce_accept_director_plan(
    state: &EngineState,
    pack: &StoryPack,
    generation_id: Uuid,
    plan: DirectorPlan,
) -> Result<Transition, CoreError> {
    let Some(pending) = state.pending.as_ref() else {
        // Late discard — nothing pending. Identity transition, no effects.
        return Ok(Transition::identity(clone_state(state)));
    };
    if pending.generation_id != generation_id {
        // Mismatched discard. Identity transition, no effects.
        return Ok(Transition::identity(clone_state(state)));
    }

    match validate_plan(&plan, &pending.checkpoint, pack) {
        Ok(validated) => {
            let choice_context = choice_quality_context(pending);
            let quality = crate::choice_quality::assess_choices(
                &choice_context,
                &validated.plan.choices,
                pack.default_choice_count() as usize,
                None,
            );
            if !quality.is_playable() {
                return Ok(reduce_provider_failed(
                    state,
                    pack,
                    pending.generation_id,
                    DomainErrorView {
                        code: "director_choice_quality_failed".to_string(),
                        title_ko: "장면 선택지 설계가 부족합니다".to_string(),
                        message_ko: format!(
                            "Writer를 실행하지 않았습니다. R을 눌러 장면 설계부터 다시 만들 수 있습니다. ({})",
                            quality.repair_instructions().replace('\n', " ")
                        ),
                        recoverable: true,
                    },
                ));
            }
            let digest = plan_digest(&plan);
            let request = build_writer_request(
                pending.generation_id,
                pack,
                &pending.checkpoint,
                pending.player_action.as_ref(),
                &validated.plan,
                digest,
            );
            let mut next = clone_state(state);
            if let Some(ref mut p) = next.pending {
                p.validated_plan = Some(Box::new(validated));
            }
            let loading = next.pending.clone();
            let loading_view = build_view(&next, pack, loading.as_ref(), None);
            let effects = vec![
                EngineEffect::RequestWriter {
                    generation_id: pending.generation_id,
                    request,
                },
                EngineEffect::PublishView(Box::new(loading_view)),
            ];
            Ok(Transition {
                state: next,
                effects,
                audit: Vec::new(),
            })
        }
        Err(err) => {
            // Restore the checkpoint byte-identically; surface a recoverable
            // error. The Writer is NEVER called for a rejected plan.
            let error_view = domain_error_view(&err);
            let mut restored = clone_state(state);
            restored.game = pending.checkpoint.clone();
            restored.pending = None;
            restored.retry_pending = Some(pending.clone());
            restored.lineage = Vec::new();
            let view = build_view(&restored, pack, None, Some(error_view.clone()));
            Ok(Transition {
                state: restored,
                effects: vec![
                    EngineEffect::ShowRecoverableError(error_view),
                    EngineEffect::PublishView(Box::new(view)),
                ],
                audit: Vec::new(),
            })
        }
    }
}

/// Handle [`EngineCommand::AcceptWriterFinish`] (2-stage path): finalize the
/// Writer text (strip + lint embedded patches), then commit the validated
/// Director plan's patch + choices with the Writer's narration.
fn reduce_accept_writer_finish(
    state: &EngineState,
    pack: &StoryPack,
    finish: WriterFinish,
) -> Result<Transition, CoreError> {
    let Some(pending) = state.pending.as_ref() else {
        return Ok(Transition::identity(clone_state(state)));
    };
    if pending.generation_id != finish.generation_id {
        return Ok(Transition::identity(clone_state(state)));
    };
    let Some(validated) = pending.validated_plan.as_ref() else {
        // No validated plan — either the host fed back a Writer finish out of
        // order, or we are on the MVP path. Identity in either case.
        return Ok(Transition::identity(clone_state(state)));
    };

    let writer: WriterResult =
        match finalize_writer_output(finish.full_text, validated, pending.generation_id) {
            Ok(result) => result,
            Err(err) => {
                let error_view = domain_error_view(&err);
                let mut restored = clone_state(state);
                restored.game = pending.checkpoint.clone();
                restored.pending = None;
                restored.retry_pending = Some(pending.clone());
                restored.lineage = Vec::new();
                let view = build_view(&restored, pack, None, Some(error_view.clone()));
                return Ok(Transition {
                    state: restored,
                    effects: vec![
                        EngineEffect::ShowRecoverableError(error_view),
                        EngineEffect::PublishView(Box::new(view)),
                    ],
                    audit: Vec::new(),
                });
            }
        };
    let mut quality = crate::narration_quality::assess_narration(
        &pending.checkpoint,
        &writer.narration,
        &validated.plan.proposed_patch,
        None,
        pending.narration_repair.is_none(),
    );
    if let Some(NarrationRepair::Writer {
        rejected_narration, ..
    }) = &pending.narration_repair
        && !crate::narration_quality::repair_is_distinct(rejected_narration, &writer.narration)
    {
        quality
            .issues
            .push(crate::narration_quality::NarrationQualityIssue::UnchangedRepair);
    }
    if !quality.is_ok() {
        let current_attempt = pending
            .narration_repair
            .as_ref()
            .map(NarrationRepair::attempt);
        match current_attempt {
            None => {
                return Ok(begin_writer_narration_repair(
                    state,
                    pack,
                    pending,
                    validated,
                    writer.narration,
                    &quality,
                    1,
                ));
            }
            Some(attempt)
                if attempt < MAX_NARRATION_REPAIR_ATTEMPTS
                    && quality.blocks_commit_after_repair() =>
            {
                return Ok(begin_writer_narration_repair(
                    state,
                    pack,
                    pending,
                    validated,
                    writer.narration,
                    &quality,
                    attempt + 1,
                ));
            }
            Some(_) if quality.blocks_commit_after_repair() => {
                return Ok(narration_repair_failed(
                    state,
                    pack,
                    pending.generation_id,
                    quality,
                ));
            }
            Some(_) => {
                // Soft leftover issues: accept Writer prose and keep playing.
            }
        }
    }
    let (mut next, audit) = assemble_accepted_2stage_turn(state, pack, pending, validated, writer);
    // AC-5/AC-8: a "length" finish means the output token cap cut the prose
    // mid-sentence. Whether the host may auto-continue depends on the
    // per-turn defensive budget: a turn that already ran its narration repair
    // is manual-only. "stop"/unreported finishes leave no truncation state.
    next.truncation = match finish.finish_reason.as_deref() {
        Some("length") if pending.narration_repair.is_some() => TruncationStatus::ManualOnly,
        Some("length") => TruncationStatus::Auto,
        _ => TruncationStatus::None,
    };
    let view = build_view(&next, pack, None, None);
    let mut effects = vec![EngineEffect::PublishView(Box::new(view))];
    if next.autosave_on_accept {
        effects.push(EngineEffect::PersistStableState {
            slot_id: AUTOSAVE_SLOT.to_string(),
            description: Some(format!("턴 {}", next.game.turn)),
        });
    }
    Ok(Transition {
        state: next,
        effects,
        audit,
    })
}

fn begin_writer_narration_repair(
    state: &EngineState,
    pack: &StoryPack,
    pending: &PendingGeneration,
    validated: &ValidatedPlan,
    rejected_narration: String,
    report: &crate::narration_quality::NarrationQualityReport,
    attempt: u8,
) -> Transition {
    let generation_id = Uuid::new_v4();
    let digest = plan_digest(&validated.plan);
    let mut request = build_writer_request(
        generation_id,
        pack,
        &pending.checkpoint,
        pending.player_action.as_ref(),
        &validated.plan,
        digest,
    );
    request.messages.push(story_model::ChatMessage {
        role: "assistant".to_string(),
        content: rejected_narration.clone(),
    });
    let repair_body = quality_repair_user_message(
        report,
        &pending.checkpoint.history,
        attempt,
        &pending.checkpoint,
        pack,
        false,
    );
    let attempt_note = if attempt >= MAX_NARRATION_REPAIR_ATTEMPTS {
        "This is the final automatic repair attempt."
    } else {
        "A second automatic repair is available if this still hard-fails."
    };
    request.messages.push(story_model::ChatMessage {
        role: "user".to_string(),
        content: format!(
            "# Writer narration quality repair\n\
             {repair_body}\n\
             Rewrite the entire player-visible Korean narration from scratch while following the same validated Director plan. \
             Emit narration only. Do not explain the repair. {attempt_note}"
        ),
    });
    if attempt >= 2 {
        bump_quality_escape_temperature(&mut request.temperature);
    }

    let mut next = clone_state(state);
    let mut repaired_pending = pending.clone();
    repaired_pending.generation_id = generation_id;
    repaired_pending.narration_repair = Some(NarrationRepair::Writer {
        rejected_narration,
        attempt,
    });
    next.pending = Some(repaired_pending.clone());
    next.retry_pending = None;
    next.lineage.push(generation_id);
    let view = build_view(&next, pack, Some(&repaired_pending), None);
    Transition {
        state: next,
        effects: vec![
            EngineEffect::RequestWriter {
                generation_id,
                request,
            },
            EngineEffect::PublishView(Box::new(view)),
        ],
        audit: Vec::new(),
    }
}

/// Recent-arc storage cap (FIFO). Keeps the prompt digest bounded; older
/// consequences persist via the engine state snapshot.
const RECENT_SUMMARY_CAP: usize = 12;

/// One-line semantic digest of an accepted turn, stored for the prompt's
/// `# Recent arc` block. Prefers the model's own `interpretation`; falls back
/// to the narration's first clause when the model omitted one.
pub fn turn_digest(narration: &str, interpretation: Option<&str>) -> String {
    if let Some(interp) = interpretation.map(str::trim).filter(|s| !s.is_empty()) {
        return interp.to_string();
    }
    crate::prompt_context::first_clause(narration, 120)
}

/// Accept a model-authored semantic digest only when every declared source id
/// resolves to committed history. A summary with no explicit sources is
/// anchored to the just-created current entry by the engine. Invalid
/// provenance discards only the derived interpretation; the already validated
/// narration remains authoritative.
fn validated_turn_digest(
    narration: &str,
    summary: &TurnSummary,
    history: &[HistoryEntry],
) -> String {
    let Some(current) = history.last() else {
        return turn_digest(narration, None);
    };
    let mut anchored = summary.clone();
    if anchored.source_history_ids.is_empty() {
        anchored.source_history_ids.push(current.id);
    }
    let sources = history.iter().collect::<Vec<_>>();
    if crate::summary::validate_summary(&anchored, &sources).is_ok() {
        turn_digest(narration, anchored.interpretation.as_deref())
    } else {
        turn_digest(narration, None)
    }
}

/// Push `digest` onto `game.recent_summaries`, keeping the most recent
/// [`RECENT_SUMMARY_CAP`] entries in 1:1 alignment with `game.history`.
fn push_recent_summary(game: &mut story_model::GameState, digest: String) {
    let queue = &mut game.recent_summaries;
    queue.push_back(digest);
    while queue.len() > RECENT_SUMMARY_CAP {
        queue.pop_front();
    }
}

/// Build the post-accept `EngineState` for the 2-stage path. Mirrors
/// [`assemble_accepted_turn`] but the narration comes from the Writer while
/// the patch + choices come from the Director's validated plan.
fn assemble_accepted_2stage_turn(
    state: &EngineState,
    pack: &StoryPack,
    pending: &PendingGeneration,
    validated: &ValidatedPlan,
    writer: WriterResult,
) -> (EngineState, Vec<StateChangeLog>) {
    let history_id = Uuid::new_v4();
    let fired_events = validated.dry_run.fired_events.clone();
    let new_memories = crate::memory::memories_from_turn(
        &validated.dry_run,
        pack,
        pending.requested_at_turn + 1,
        history_id,
    );

    let mut game = validated.dry_run.state.clone();
    game.turn = pending.requested_at_turn + 1;
    let selected_choice = selected_choice_from_pending(pending);

    if pending.player_choice_id != OPENING_CHOICE_ID
        && pending.player_choice_id != FREE_ACTION_CHOICE_ID
    {
        let label = pending
            .checkpoint
            .history
            .last()
            .and_then(|h| h.choices.iter().find(|c| c.id == pending.player_choice_id))
            .map(|c| c.label.clone())
            .unwrap_or_default();
        game.last_choice = Some(ChoiceRef {
            choice_id: pending.player_choice_id.clone(),
            label,
            turn: pending.requested_at_turn,
        });
    }

    crate::memory::resolve_memories(&mut game.memories, &fired_events);
    game.memories.extend(new_memories);

    let mut narration = writer.narration.clone();
    let mut choices = validated.plan.choices.clone();
    apply_resolved_ending(
        &mut narration,
        &mut choices,
        validated.dry_run.ending.as_deref(),
        pack,
    );
    let entry = HistoryEntry {
        id: history_id,
        turn: game.turn,
        scene_id: game.current_scene_id.clone(),
        created_at: Utc::now(),
        narration,
        player_action: recorded_player_action(pending),
        choices,
        applied_patch: validated.plan.proposed_patch.clone(),
        generation_id: pending.generation_id,
        narration_source_en: None,
        media: None,
    };
    game.history.push(entry);
    push_recent_summary(&mut game, turn_digest(&writer.narration, None));
    crate::narrative::advance_after_accept(&mut game, pack, selected_choice.as_ref());
    crate::narrative::mark_recalled(&mut game, pack);
    game.stable_generation_id = Some(pending.generation_id);
    apply_lorebook_delta(&mut game, pending);

    let mut checkpoints = state.checkpoints.clone();
    upsert_current_checkpoint(&mut checkpoints, &game);

    let current_variants = current_variants_for(&state.variant_pool, &game);
    let audit = validated.dry_run.change_log.clone();
    let next = EngineState {
        game,
        pack_metadata: state.pack_metadata.clone(),
        pending: None,
        retry_pending: None,
        lineage: Vec::new(),
        checkpoints,
        audit_tail: extend_audit_tail(&state.audit_tail, &audit),
        autosave_on_accept: state.autosave_on_accept,
        use_director_writer: state.use_director_writer,
        narration_language: state.narration_language,
        lorebook_override: state.lorebook_override.clone(),
        suggested_action: state.suggested_action.clone(),
        variant_pool: state.variant_pool.clone(),
        current_variants,
        // The truncation caller (reduce_accept_writer_finish) overrides this
        // for a "length" finish; a committed turn always retires the stale
        // side-result flag.
        truncation: TruncationStatus::None,
        empty_side_result: false,
        // Successful normal-turn accept clears quality escape diagnostics.
        quality_pressure: 0,
        last_narration_quality: None,
    };
    // The writer lint pass is non-fatal; the offending text has already been
    // stripped. Surfacing it through the engine is future work (a tracing
    // log or a HistoryEntry warning) — for MVP it is intentionally dropped.
    let _ = writer.lint;
    (next, audit)
}

// ---------------------------------------------------------------------------
// turn acceptance helpers
// ---------------------------------------------------------------------------

/// Build the post-accept `EngineState` from the reducer result + draft.
///
/// - `turn` bumps by exactly 1 from `requested_at_turn`.
/// - A new `HistoryEntry` is appended (choices offered, applied patch, draft
///   narration). `player_action` records both direct text and numbered choices
///   so the transcript can show what led to the scene. The chosen id
///   is recorded on `game.last_choice` (skipped for the opening and free-action
///   sentinels).
/// - The pending generation is cleared and the committed state is pushed onto
///   the checkpoint ring for later [`EngineCommand::RestoreCheckpoint`].
fn assemble_accepted_turn(
    state: &EngineState,
    pack: &StoryPack,
    pending: &PendingGeneration,
    draft: story_model::GeneratedTurnDraft,
    result: ApplyResult,
) -> (EngineState, Vec<StateChangeLog>) {
    // Derive long-term memories from this turn's fired events BEFORE we move
    // `result.state` (ST-029). The history-entry id is generated once and used
    // both as the memory's `source_history_id` and the actual `HistoryEntry`
    // id, so every memory traces to a real, present source entry.
    let history_id = Uuid::new_v4();
    let fired_events = result.fired_events.clone();
    let new_memories =
        crate::memory::memories_from_turn(&result, pack, pending.requested_at_turn + 1, history_id);

    let ending = result.ending.clone();
    let mut game = result.state;
    game.turn = pending.requested_at_turn + 1;
    let selected_choice = selected_choice_from_pending(pending);

    // Record the player's choice (skip for the opening and free-action
    // sentinels — neither corresponds to a prepared choice).
    if pending.player_choice_id != OPENING_CHOICE_ID
        && pending.player_choice_id != FREE_ACTION_CHOICE_ID
    {
        let label = pending
            .checkpoint
            .history
            .last()
            .and_then(|h| h.choices.iter().find(|c| c.id == pending.player_choice_id))
            .map(|c| c.label.clone())
            .unwrap_or_default();
        game.last_choice = Some(ChoiceRef {
            choice_id: pending.player_choice_id.clone(),
            label,
            turn: pending.requested_at_turn,
        });
    }

    // Resolve prior memories against this turn's fired events, then append the
    // new ones. Resolution is deterministic and never deletes a memory — it
    // only clears the `unresolved` flag of matching priors.
    crate::memory::resolve_memories(&mut game.memories, &fired_events);
    game.memories.extend(new_memories);

    let mut narration = draft.narration.clone();
    let mut choices = draft.choices.clone();
    apply_resolved_ending(&mut narration, &mut choices, ending.as_deref(), pack);
    let entry = HistoryEntry {
        id: history_id,
        turn: game.turn,
        scene_id: game.current_scene_id.clone(),
        created_at: Utc::now(),
        narration,
        player_action: recorded_player_action(pending),
        choices,
        applied_patch: draft.proposed_patch.clone(),
        generation_id: draft.generation_id,
        // EN-first sessions pair the committed Korean narration with the
        // English source it was translated from; `None` on the native path.
        narration_source_en: draft.narration_source_en.clone(),
        media: None,
    };
    game.history.push(entry);
    let digest = validated_turn_digest(&draft.narration, &draft.summary, &game.history);
    push_recent_summary(&mut game, digest);
    crate::narrative::advance_after_accept(&mut game, pack, selected_choice.as_ref());
    crate::narrative::mark_recalled(&mut game, pack);
    game.stable_generation_id = Some(draft.generation_id);
    apply_lorebook_delta(&mut game, pending);

    // Push the just-committed state onto the checkpoint ring (cap keeps the
    // most recent CHECKPOINT_RING entries).
    let mut checkpoints = state.checkpoints.clone();
    upsert_current_checkpoint(&mut checkpoints, &game);

    let current_variants = current_variants_for(&state.variant_pool, &game);
    let next = EngineState {
        game,
        pack_metadata: state.pack_metadata.clone(),
        pending: None,
        retry_pending: None,
        lineage: Vec::new(),
        checkpoints,
        audit_tail: extend_audit_tail(&state.audit_tail, &result.change_log),
        autosave_on_accept: state.autosave_on_accept,
        use_director_writer: state.use_director_writer,
        narration_language: state.narration_language,
        lorebook_override: state.lorebook_override.clone(),
        suggested_action: state.suggested_action.clone(),
        variant_pool: state.variant_pool.clone(),
        current_variants,
        // Regular single-pass commit: no finish_reason exists on this path
        // (the provider consumes length repairs internally), so any previous
        // truncation badge retires with the displayed turn it described.
        truncation: TruncationStatus::None,
        empty_side_result: false,
        // Successful normal-turn accept clears quality escape diagnostics.
        quality_pressure: 0,
        last_narration_quality: None,
    };
    (next, result.change_log)
}

/// Re-apply the request-time lorebook activation batch onto the accepted
/// turn's game state. Activations are recorded when the prompt is built, but
/// accept rebuilds the game from `pending.checkpoint`, which predates the
/// recording — without this merge every accept silently dropped the batch
/// and reset sticky/cooldown timers (F-3). Cancel/failure never call this,
/// so a turn that never committed keeps the timers clean.
fn apply_lorebook_delta(game: &mut GameState, pending: &PendingGeneration) {
    if pending.lorebook_activations.is_empty() {
        return;
    }
    let upcoming = pending.requested_at_turn + 1;
    // One batch per turn: re-applying replaces that turn's records only.
    game.lorebook_activations
        .retain(|record| record.turn != upcoming);
    game.lorebook_activations
        .extend(pending.lorebook_activations.iter().cloned());
    game.lorebook_activations.sort_by_key(|record| record.turn);
    if game.lorebook_activations.len() > story_model::LOREBOOK_LEDGER_CAP {
        let excess = game.lorebook_activations.len() - story_model::LOREBOOK_LEDGER_CAP;
        game.lorebook_activations.drain(0..excess);
    }
}

/// Build the cycle holder for the just-committed turn: the accepted
/// narration first, then this turn's undone narrations from the session
/// variant pool (deduped, capped). `None` while there is nothing to cycle.
fn current_variants_for(
    pool: &BTreeMap<u32, Vec<String>>,
    game: &GameState,
) -> Option<(u32, usize, Vec<String>)> {
    let seeded = pool.get(&game.turn)?;
    let accepted = game.history.last()?.narration.clone();
    let mut variants = vec![accepted];
    for narration in seeded {
        if variants.iter().any(|existing| existing == narration) {
            continue;
        }
        variants.push(narration.clone());
        if variants.len() == VARIANT_CAP {
            break;
        }
    }
    (variants.len() > 1).then_some((game.turn, 0, variants))
}

fn apply_resolved_ending(
    narration: &mut String,
    choices: &mut Vec<story_model::Choice>,
    ending_id: Option<&str>,
    pack: &StoryPack,
) {
    let Some(ending_id) = ending_id else {
        return;
    };
    let label = pack
        .rules
        .endings
        .get(ending_id)
        .map(|ending| ending.label.as_str())
        .unwrap_or(ending_id);
    narration.push_str("\n\n[엔딩] ");
    narration.push_str(label);
    choices.clear();
}

/// Persist the action that led into a generated scene. Numbered choices are
/// represented like free input so history and the stacked TUI transcript can
/// show the player's actual direction.
fn selected_choice_from_pending(pending: &PendingGeneration) -> Option<story_model::Choice> {
    if pending.player_choice_id == OPENING_CHOICE_ID
        || pending.player_choice_id == FREE_ACTION_CHOICE_ID
    {
        return None;
    }
    pending
        .checkpoint
        .history
        .last()
        .and_then(|entry| {
            entry
                .choices
                .iter()
                .find(|choice| choice.id == pending.player_choice_id)
        })
        .cloned()
}

/// Project the numbered action currently being generated into the quality
/// context. `game.last_choice` is normally updated only after a turn commits,
/// but choice assessment happens before that commit and must still reject an
/// immediate paraphrase of what the player just selected.
fn choice_quality_context(pending: &PendingGeneration) -> GameState {
    let mut game = pending.checkpoint.clone();
    if let Some(selected) = selected_choice_from_pending(pending) {
        game.last_choice = Some(ChoiceRef {
            choice_id: selected.id,
            label: selected.label,
            turn: pending.requested_at_turn,
        });
    }
    game
}

fn recorded_player_action(pending: &PendingGeneration) -> Option<ParsedAction> {
    if let Some(action) = &pending.player_action {
        return Some(action.clone());
    }
    if matches!(
        pending.player_choice_id.as_str(),
        OPENING_CHOICE_ID | FREE_ACTION_CHOICE_ID
    ) {
        return None;
    }
    let choice = pending.checkpoint.history.last().and_then(|entry| {
        entry
            .choices
            .iter()
            .find(|choice| choice.id == pending.player_choice_id)
    })?;
    Some(ParsedAction {
        action_type: ActionType::GeneralAction,
        target: choice.target.clone(),
        intent: Some(choice.intent.clone()),
        tone: choice.tone.clone(),
        content: choice.label.clone(),
        original_text: choice.label.clone(),
        confidence: Some(1.0),
    })
}

/// Append `new_entries` to the audit tail, trimming to the most recent
/// [`AUDIT_TAIL_CAP`] entries so the save payload stays compact.
fn extend_audit_tail(
    existing: &[StateChangeLog],
    new_entries: &[StateChangeLog],
) -> Vec<StateChangeLog> {
    let mut out = Vec::with_capacity(existing.len() + new_entries.len());
    out.extend_from_slice(existing);
    out.extend_from_slice(new_entries);
    if out.len() > AUDIT_TAIL_CAP {
        let drop_n = out.len() - AUDIT_TAIL_CAP;
        out.drain(0..drop_n);
    }
    out
}

/// Replace the checkpoint for the same committed state identity, or append a
/// new bounded entry when the state came from a restored save that had no
/// in-memory checkpoint ring. Choice-only refreshes use this to keep rewind
/// state aligned with the currently visible choices.
fn upsert_current_checkpoint(checkpoints: &mut Vec<Checkpoint>, game: &GameState) {
    if let Some(existing) = checkpoints.iter_mut().rev().find(|checkpoint| {
        checkpoint.game.session_id == game.session_id
            && checkpoint.game.turn == game.turn
            && checkpoint.game.stable_generation_id == game.stable_generation_id
    }) {
        existing.game = game.clone();
        return;
    }
    checkpoints.push(Checkpoint {
        id: Uuid::new_v4(),
        game: game.clone(),
    });
    if checkpoints.len() > CHECKPOINT_RING {
        let drop_n = checkpoints.len() - CHECKPOINT_RING;
        checkpoints.drain(0..drop_n);
    }
}

// ---------------------------------------------------------------------------
// initial state construction
// ---------------------------------------------------------------------------

/// Build a fresh `GameState` for `pack`: location/time/chapter from
/// `metadata.initial_state`, one `CharacterState` per character def with
/// pack-declared numeric defaults, known facts, initial relationship stage,
/// and a `Neutral` emotion.
fn build_initial_game_state(pack: &StoryPack) -> GameState {
    let init = &pack.metadata.initial_state;
    let characters = pack
        .characters
        .iter()
        .map(|(id, def)| {
            (
                id.clone(),
                CharacterState {
                    affection: initial_character_stat(pack, &id.0, "affection"),
                    trust: initial_character_stat(pack, &id.0, "trust"),
                    tension: initial_character_stat(pack, &id.0, "tension"),
                    relationship_stage: def.initial_player_relationship,
                    current_emotion: Emotion::Neutral,
                    known_facts: def.known_facts.iter().cloned().collect(),
                    address_form_overrides: Default::default(),
                },
            )
        })
        .collect();
    let flags = pack
        .rules
        .allowed_flags
        .iter()
        .map(|id| (id.clone(), false))
        .collect();
    let numbers = pack
        .rules
        .numbers
        .iter()
        .map(|(id, def)| (id.clone(), def.default))
        .collect();
    GameState {
        save_schema_version: story_model::SAVE_SCHEMA_VERSION,
        story_id: pack.metadata.story_id.clone(),
        story_version: pack.metadata.story_version.clone(),
        pack_schema_version: pack.metadata.schema_version.clone(),
        session_id: Uuid::new_v4(),
        current_chapter: init.chapter.clone(),
        current_scene_id: init.scene.clone(),
        turn: 0,
        location: init.location.clone(),
        time_slot: init.time_slot,
        active_route: None,
        characters,
        flags,
        numbers,
        strings: Default::default(),
        inventory: Default::default(),
        occurred_events: Default::default(),
        recent_summaries: Default::default(),
        memories: Default::default(),
        history: Vec::new(),
        last_choice: None,
        revision: 0,
        stable_generation_id: None,
        lorebook_activations: Vec::new(),
    }
}

fn initial_character_stat(pack: &StoryPack, character_id: &str, axis: &str) -> i16 {
    pack.rules
        .numbers
        .get(&format!("{character_id}.{axis}"))
        .and_then(|def| i16::try_from(def.default).ok())
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// view construction
// ---------------------------------------------------------------------------

/// Build the [`AppViewModel`] for the given state. Narration + choices come
/// from the latest history entry (or the pack opening on turn 0). The primary
/// character (first in key order) supplies the status stats.
pub fn build_view(
    state: &EngineState,
    pack: &StoryPack,
    loading: Option<&PendingGeneration>,
    error: Option<DomainErrorView>,
) -> AppViewModel {
    let game = &state.game;
    let primary: Option<&CharacterId> = game.characters.keys().next();
    let (affection, trust, tension) = primary
        .and_then(|id| game.characters.get(id))
        .map(|c| (Some(c.affection), Some(c.trust), Some(c.tension)))
        .unwrap_or((None, None, None));
    let (affection_delta, trust_delta, tension_delta) = game
        .history
        .last()
        .and_then(|entry| {
            primary.map(|id| {
                (
                    entry.applied_patch.affection_delta.get(id).copied(),
                    entry.applied_patch.trust_delta.get(id).copied(),
                    entry.applied_patch.tension_delta.get(id).copied(),
                )
            })
        })
        .unwrap_or((None, None, None));

    let location_display = pack
        .rules
        .locations
        .get(&game.location)
        .map(|l| l.display_name.clone())
        .unwrap_or_else(|| game.location.0.clone());

    let (narration, choices) = match game.history.last() {
        Some(entry) => (
            entry.narration.clone(),
            entry
                .choices
                .iter()
                .map(|c| story_model::ChoiceView {
                    id: c.id.clone(),
                    label: c.label.clone(),
                    risk: c.risk,
                    preview: c
                        .preview
                        .clone()
                        .filter(|preview| !preview.trim().is_empty())
                        .or_else(|| {
                            (!c.intent.trim().is_empty()).then(|| c.intent.trim().to_string())
                        }),
                })
                .collect::<Vec<_>>(),
        ),
        None => (pack.opening_md.clone(), Vec::new()),
    };

    // Loading phase label: the EN-first pipeline splits the wait into the
    // English draft ("원고 생성 중...") and the Korean translation pass
    // ("번역 중..."); the 2-stage Director/Writer path splits it into the plan
    // ("장면 기획 중...") and the prose ("본문 작성 중..."); native single-pass
    // sessions keep the single "생성 중..." label. The renderer keeps its own
    // "본문 작성 중..." once Writer chunks actually stream and otherwise defers
    // to this label, falling back to "장면 기획 중..." only when empty.
    let loading_state = loading.map(|p| LoadingState {
        generation_id: p.generation_id,
        message_ko: if p.awaiting_translation.is_some() {
            "번역 중...".to_string()
        } else if state.narration_language == NarrationLanguage::EnTranslate {
            "원고 생성 중...".to_string()
        } else if state.use_director_writer && p.validated_plan.is_none() {
            "장면 기획 중...".to_string()
        } else if state.use_director_writer {
            "본문 작성 중...".to_string()
        } else {
            "생성 중...".to_string()
        },
    });

    // Newest committed checkpoint strictly older than the current turn: the
    // one-key undo target. Same-turn entries (choice refreshes) and the
    // current turn never match, so undo always steps back one full turn.
    let undo_checkpoint_id = state
        .checkpoints
        .iter()
        .rev()
        .find(|checkpoint| checkpoint.game.turn < game.turn)
        .map(|checkpoint| checkpoint.id);

    // Variant badge: shown only while the displayed narration is one of
    // several for this turn (see CycleTurnVariant); undo and a plain new
    // turn reset it to `None`. While loading the badge simply sits under
    // the loading overlay — no dedicated reset.
    let variant_label = match &state.current_variants {
        Some((turn, index, variants)) if *turn == game.turn && variants.len() > 1 => {
            Some(format!("변형 {}/{}", index + 1, variants.len()))
        }
        _ => None,
    };

    // Cast roster: live character state joined with the pack's display names,
    // iterated in `game.characters` key order (deterministic). A character
    // the pack no longer declares keeps its id as the display name instead of
    // disappearing from the roster.
    let cast = game
        .characters
        .iter()
        .map(|(id, live)| story_model::CharacterStatusView {
            id: id.clone(),
            name: pack
                .characters
                .get(id)
                .map(|character| character.name.clone())
                .unwrap_or_else(|| id.0.clone()),
            relationship_stage: live.relationship_stage,
            current_emotion: live.current_emotion,
            affection: live.affection,
            trust: live.trust,
            tension: live.tension,
        })
        .collect();

    AppViewModel {
        screen: Screen::Story,
        story_title: pack.metadata.title.clone(),
        chapter: game.current_chapter.clone(),
        location_display,
        time_slot: game.time_slot,
        narration,
        choices,
        status: story_model::StatusLine {
            route: game.active_route.clone(),
            affection,
            trust,
            tension,
            turn: game.turn,
            affection_delta,
            trust_delta,
            tension_delta,
        },
        loading: loading_state,
        error,
        undo_checkpoint_id,
        variant_label,
        cast,
        truncation: state.truncation,
        empty_side_result: state.empty_side_result,
    }
}

// ---------------------------------------------------------------------------
// request construction
// ---------------------------------------------------------------------------

/// Build a compact, compatibility-safe choice-only repair request.
///
/// Sending the entire story prompt made a three-choice rewrite cost almost as
/// much as a new scene. This request therefore uses a choice-only JSON contract
/// and carries only the current dramatic state, recent summaries, the committed
/// scene tail, and rejected offers. The reducer deliberately commits only
/// `choices`.
fn build_choice_refresh_request(
    generation_id: Uuid,
    pack: &StoryPack,
    game: &GameState,
    report: Option<&crate::choice_quality::ChoiceQualityReport>,
    additionally_rejected: &[story_model::Choice],
) -> TurnRequest {
    // Do not echo rejected text back to a small model. Exact negative examples
    // anchor it to the very wording we are trying to escape, and each retry
    // otherwise grows the prompt. The reducer still keeps all rejected offers
    // for deterministic duplicate detection; the model only needs the reason
    // and a clean positive design brief.
    let rejected_count =
        game.history.last().map_or(0, |entry| entry.choices.len()) + additionally_rejected.len();
    let failed_rule_count = report.map_or(0, |report| report.issues.len());
    let story_hooks = game
        .characters
        .iter()
        .flat_map(|(id, state)| {
            let name = pack
                .characters
                .get(id)
                .map(|character| character.name.as_str())
                .unwrap_or(id.0.as_str());
            state
                .known_facts
                .iter()
                .map(move |fact| format!("- {name}: {fact}"))
        })
        .take(6)
        .collect::<Vec<_>>()
        .join("\n");
    let allowed_locations = pack
        .rules
        .locations
        .get(&game.location)
        .map(|current| {
            std::iter::once(current.display_name.as_str())
                .chain(current.adjacent.iter().filter_map(|id| {
                    pack.rules
                        .locations
                        .get(id)
                        .map(|location| location.display_name.as_str())
                }))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_else(|| game.location.0.clone());
    let scene = game
        .history
        .last()
        .map(|entry| truncate_choice_context(&entry.narration, 1_000))
        .unwrap_or_else(|| truncate_choice_context(&pack.opening_md, 1_000));
    let choice_count = pack.default_choice_count() as usize;

    TurnRequest {
        generation_id,
        model: "mock".to_string(),
        temperature: 0.75,
        top_p: 0.95,
        top_k: 50,
        max_tokens: 900,
        json_schema: Some(generated_choices_json_schema(choice_count)),
        messages: vec![
            story_model::ChatMessage {
                role: "system".to_string(),
                content: format!(
                    "전체 이용가 한국어 인터랙티브 소설의 선택지 {choice_count}개만 JSON으로 쓴다. 작품의 장르와 현재 장면에 맞추고 전체 이용가 범위를 지킨다. 플레이어 행동 강제는 금지한다. 장면·설명·생각·<think>는 쓰지 않는다. 각 항목은 label, intent, risk, preview만 쓴다. label은 20자 이내의 완결된 플레이어 행동, intent는 30자 이내의 실제 목적, preview는 45자 이내의 즉시 변화다. 모두 자연스러운 완결형 한국어다. 주어진 사실·장소·물건 밖의 방, 분실물, 과거 사건을 발명하지 않는다."
                ),
            },
            story_model::ChatMessage {
                role: "user".to_string(),
                content: format!(
                    "작품: {}\n현재 장소: {} / 허용 장소: {} / 시간: {:?} / 턴: {}\n핵심 사실:\n{}\n\n현재 장면 끝:\n{}\n\n이전 후보 {}개가 품질 규칙 {}개를 어겨 거절됐다. 문장은 보여 주지 않으니 복사하지 말고 새 행동을 만든다.\n\n{}\n각 label에 서로 다른 핵심 사실이나 장면 물건을 직접 쓴다. 반드시 플레이어가 지금 실행할 동사로 끝낸다. 상대 반응이나 새 사실 자체는 선택지가 아니다. 상대가 주어인 행동은 금지한다. JSON 외에는 출력하지 않는다.",
                    pack.metadata.title,
                    game.location.0,
                    allowed_locations,
                    game.time_slot,
                    game.turn,
                    if story_hooks.is_empty() {
                        "- 없음"
                    } else {
                        &story_hooks
                    },
                    scene,
                    rejected_count,
                    failed_rule_count,
                    crate::choice_quality::compact_design_prompt(game, pack)
                ),
            },
        ],
        frequency_penalty: None,
        presence_penalty: None,
    }
}

fn generated_choices_json_schema(choice_count: usize) -> story_model::serde_json::Value {
    story_model::serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["choices"],
        "properties": {
            "choices": {
                "type": "array",
                "minItems": choice_count,
                "maxItems": choice_count,
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["label", "intent", "risk", "preview"],
                    "properties": {
                        "label": {"type": "string", "minLength": 1, "maxLength": 36},
                        "intent": {"type": "string", "minLength": 1, "maxLength": 72},
                        "risk": {"type": "string", "enum": ["safe", "low", "medium", "high", "severe"]},
                        "preview": {"type": "string", "minLength": 1, "maxLength": 72}
                    }
                }
            }
        }
    })
}

fn truncate_choice_context(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let tail = text
        .chars()
        .rev()
        .take(max_chars)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<String>();
    format!("…{tail}")
}

/// Build a [`TurnRequest`] for one generation: deterministic system + user
/// prompt via [`build_prompt_with_choice`] and MVP sampling defaults. The
/// provider decides whether to send the schema based on its structured-output
/// mode. When `player_action` is `Some`, the prompt carries the parsed
/// free-text action plus the player-sovereignty clause.
/// `narration_language` selects the prompt's narration-language contract
/// ([`NarrationLanguage::EnTranslate`] narrates in English for the separate
/// translation pass).
fn build_turn_request(
    generation_id: Uuid,
    pack: &StoryPack,
    game: &GameState,
    player_action: Option<&ParsedAction>,
    player_choice: Option<&story_model::Choice>,
    narration_language: NarrationLanguage,
) -> TurnRequest {
    let bundle = build_prompt_with_choice(
        pack,
        game,
        &game.history,
        player_action,
        player_choice,
        narration_language,
    );
    let messages = vec![
        story_model::ChatMessage {
            role: "system".to_string(),
            content: bundle.system,
        },
        story_model::ChatMessage {
            role: "user".to_string(),
            content: bundle.user,
        },
    ];
    TurnRequest {
        generation_id,
        messages,
        model: "mock".to_string(),
        temperature: 0.8,
        top_p: 0.95,
        top_k: 40,
        max_tokens: 2048,
        json_schema: Some(generated_turn_json_schema(
            pack.default_choice_count() as usize,
            &pack.rules,
            !pack.characters.is_empty(),
        )),
        frequency_penalty: None,
        presence_penalty: None,
    }
}

/// JSON Schema sent to OpenAI-compatible providers that support structured
/// output. Rust still performs strict parsing and reducer validation after the
/// response; this schema prevents common malformed-Qwen/MLX output shapes.
///
/// Reference-keyed patch maps are closed (`maxProperties: 0`) when the pack
/// defines no matching registry entries: any key the model emitted there
/// would be invalid, so the schema stops it at the source instead of leaving
/// it to the validator's drop path. JSON Schema cannot constrain keys to an
/// id list, which is why non-empty registries stay free-form.
fn generated_turn_json_schema(
    choice_count: usize,
    rules: &StoryRules,
    has_characters: bool,
) -> story_model::serde_json::Value {
    use story_model::serde_json::json;
    let integer = json!({"type": "integer"});
    story_model::serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["narration", "choices", "state_patch", "summary"],
        "properties": {
            "narration": {"type": "string", "minLength": 1, "maxLength": 3600},
            "choices": {
                "type": "array",
                "minItems": choice_count,
                "maxItems": choice_count,
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["id", "label", "intent", "tone", "target", "risk", "hidden_requirements", "preview"],
                    "properties": {
                        "id": {"type": "string", "minLength": 1, "maxLength": 40},
                        "label": {"type": "string", "minLength": 1, "maxLength": 36},
                        "intent": {"type": "string", "minLength": 1, "maxLength": 72},
                        "tone": {"type": ["string", "null"], "maxLength": 20},
                        "target": {"type": ["string", "null"], "maxLength": 40},
                        "risk": {"type": "string", "enum": ["safe", "low", "medium", "high", "severe"]},
                        "hidden_requirements": {"type": "array", "maxItems": 4, "items": {"type": "object"}},
                        "preview": {"type": "string", "minLength": 1, "maxLength": 72}
                    }
                }
            },
            "state_patch": {
                "type": "object",
                "additionalProperties": false,
                "required": ["affection_delta", "trust_delta", "tension_delta", "relationship_transitions", "set_flags", "number_delta", "set_strings", "inventory_delta", "add_events", "next_location", "next_time_slot", "proposed_route"],
                "properties": {
                    "affection_delta": keyed_object_schema(!has_characters, integer.clone()),
                    "trust_delta": keyed_object_schema(!has_characters, integer.clone()),
                    "tension_delta": keyed_object_schema(!has_characters, integer.clone()),
                    "relationship_transitions": keyed_object_schema(!has_characters, json!({"type": "string", "maxLength": 40})),
                    "set_flags": keyed_object_schema(rules.allowed_flags.is_empty(), json!({"type": "boolean"})),
                    "number_delta": keyed_object_schema(rules.numbers.is_empty(), integer.clone()),
                    "set_strings": keyed_object_schema(rules.strings.is_empty(), json!({"type": "string", "maxLength": 160})),
                    "inventory_delta": keyed_object_schema(rules.allowed_items.is_empty(), integer.clone()),
                    "add_events": if rules.events.is_empty() {
                        json!({"type": "array", "maxItems": 0})
                    } else {
                        json!({"type": "array", "maxItems": 8, "items": {"type": "string", "maxLength": 80}})
                    },
                    "next_location": {"type": ["string", "null"], "maxLength": 80},
                    "next_time_slot": {"type": ["string", "null"], "maxLength": 40},
                    "proposed_route": {"type": ["string", "null"], "maxLength": 80}
                }
            },
            "summary": {
                "type": "object",
                "additionalProperties": false,
                "required": ["facts", "unresolved", "relationship_changes", "knowledge_changes", "interpretation", "address_form_changes", "important_player_actions", "source_history_ids"],
                "properties": {
                    "facts": {"type": "array", "maxItems": 8, "items": {"type": "string", "maxLength": 240}},
                    "unresolved": {"type": "array", "maxItems": 8, "items": {"type": "string", "maxLength": 240}},
                    "relationship_changes": {"type": "array", "maxItems": 8, "items": {"type": "string", "maxLength": 240}},
                    "knowledge_changes": {"type": "array", "maxItems": 8, "items": {"type": "string", "maxLength": 240}},
                    "interpretation": {"type": ["string", "null"], "maxLength": 400},
                    "address_form_changes": {"type": "array", "maxItems": 8, "items": {"type": "string", "maxLength": 240}},
                    "important_player_actions": {"type": "array", "maxItems": 8, "items": {"type": "string", "maxLength": 240}},
                    // Provenance is advisory metadata. The recovery layer
                    // discards non-UUID values instead of rejecting a usable
                    // scene, so do not force every local server to implement
                    // UUID-pattern constrained decoding.
                    "source_history_ids": {"type": "array", "maxItems": 8, "items": {"type": "string", "maxLength": 80}}
                }
            }
        }
    })
}

/// Schema for one reference-keyed patch map. A pack that defines no matching
/// registry entries makes ANY key invalid, so the schema closes the map
/// (`maxProperties: 0`) instead of inviting keys the validator must drop;
/// otherwise the map stays free-form and bounded like before.
fn keyed_object_schema(
    registry_empty: bool,
    value: story_model::serde_json::Value,
) -> story_model::serde_json::Value {
    use story_model::serde_json::json;
    if registry_empty {
        json!({"type": "object", "maxProperties": 0})
    } else {
        json!({"type": "object", "maxProperties": 12, "additionalProperties": value})
    }
}

/// Build a [`DirectorRequest`] for the 2-stage path. Mirrors
/// [`build_turn_request`] but targets the non-streaming Director call (lower
/// temperature, smaller budget — a Director plan is short).
fn build_director_request(
    generation_id: Uuid,
    pack: &StoryPack,
    game: &GameState,
    player_action: Option<&ParsedAction>,
    player_choice: Option<&story_model::Choice>,
) -> DirectorRequest {
    let bundle = build_prompt_with_choice(
        pack,
        game,
        &game.history,
        player_action,
        player_choice,
        // The 2-stage path narrates natively in Korean (its Writer override
        // says so), so the EN-first language contract never applies here.
        NarrationLanguage::Ko,
    );
    let mut system = bundle.system;
    system.push_str("\n\n# Director stage override\n");
    system.push_str(&pack.prompts.director);
    system.push_str(
        "\nThis request is the Director stage. Return only one DirectorPlan JSON object matching the supplied schema; do not return GeneratedTurn narration.",
    );
    let messages = vec![
        story_model::ChatMessage {
            role: "system".to_string(),
            content: system,
        },
        story_model::ChatMessage {
            role: "user".to_string(),
            content: bundle.user,
        },
    ];
    DirectorRequest {
        generation_id,
        messages,
        model: "mock".to_string(),
        temperature: 0.3,
        top_p: 0.9,
        top_k: 40,
        // The Director plan is a large Korean JSON object (scene_goal, beats,
        // emotion_arcs, outfits, ambient_situation, reveal lists, a patch and
        // 3–4 choices × 7 fields). 1024 tokens truncated it mid-object. The
        // live provider overrides this with the operator's `max_tokens`; this
        // default only binds callers that bypass that override (mock, tests).
        max_tokens: 6144,
        // Guide constrained decoding toward the DirectorPlan shape so the model
        // emits required fields (scene_goal, choices, ...) under the canonical
        // keys. Rust still strict-parses + validates afterward; the provider
        // only attaches this when structured output is enabled.
        json_schema: Some(director_plan_json_schema(
            pack.default_choice_count() as usize,
            &pack.rules,
            !pack.characters.is_empty(),
        )),
    }
}

/// JSON Schema for [`story_model::DirectorPlan`], sent to OpenAI-compatible
/// providers that support structured output. Unlike [`generated_turn_json_schema`]
/// this is not declared `strict`: the plan's nested maps (emotion_arcs,
/// character_outfits keyed by dynamic character ids) and many optional fields
/// make full strict mode brittle on local guided-decoding servers. The required
/// set is exactly what makes a plan pass [`crate::director::validate_plan`] —
/// everything else is guidance the model may include.
///
/// Reference-keyed `proposed_patch` maps close the same way the turn schema
/// does (see [`keyed_object_schema`]), just without the 12-key cap the
/// Director schema never had.
fn director_plan_json_schema(
    choice_count: usize,
    rules: &StoryRules,
    has_characters: bool,
) -> story_model::serde_json::Value {
    use story_model::serde_json::json;
    story_model::serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["scene_goal", "proposed_patch", "choices", "end_condition"],
        "properties": {
            "scene_goal": {"type": "string"},
            "required_beats": {"type": "array", "items": {"type": "string"}},
            "emotion_arcs": {
                "type": "object",
                "additionalProperties": {
                    "type": "object",
                    "properties": {
                        "character": {"type": "string"},
                        "from": {"type": "string"},
                        "to": {"type": "string"},
                        "reason": {"type": ["string", "null"]}
                    }
                }
            },
            "character_outfits": {
                "type": "object",
                "additionalProperties": {"type": "string"}
            },
            "ambient_situation": {"type": ["string", "null"]},
            "reveal_fact_ids": {"type": "array", "items": {"type": "string"}},
            "must_not_reveal_fact_ids": {"type": "array", "items": {"type": "string"}},
            "proposed_patch": {
                "type": "object",
                "properties": {
                    "affection_delta": keyed_object_schema(!has_characters, json!({"type": "integer"})),
                    "trust_delta": keyed_object_schema(!has_characters, json!({"type": "integer"})),
                    "tension_delta": keyed_object_schema(!has_characters, json!({"type": "integer"})),
                    "relationship_transitions": keyed_object_schema(!has_characters, json!({"type": "string"})),
                    "set_flags": keyed_object_schema(rules.allowed_flags.is_empty(), json!({"type": "boolean"})),
                    "number_delta": keyed_object_schema(rules.numbers.is_empty(), json!({"type": "integer"})),
                    "set_strings": keyed_object_schema(rules.strings.is_empty(), json!({"type": "string"})),
                    "inventory_delta": keyed_object_schema(rules.allowed_items.is_empty(), json!({"type": "integer"})),
                    "add_events": if rules.events.is_empty() {
                        json!({"type": "array", "maxItems": 0})
                    } else {
                        json!({"type": "array", "items": {"type": "string"}})
                    },
                    "next_location": {"type": ["string", "null"]},
                    "next_time_slot": {"type": ["string", "null"]},
                    "proposed_route": {"type": ["string", "null"]}
                }
            },
            "choices": {
                "type": "array",
                "minItems": choice_count,
                "maxItems": choice_count,
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["id", "label", "intent", "tone", "target", "risk", "hidden_requirements", "preview"],
                    "properties": {
                        "id": {"type": "string"},
                        "label": {"type": "string"},
                        "intent": {"type": "string"},
                        "tone": {"type": ["string", "null"]},
                        "target": {"type": ["string", "null"]},
                        "risk": {"type": "string"},
                        "hidden_requirements": {"type": "array", "items": {"type": "string"}},
                        "preview": {"type": "string", "minLength": 1}
                    }
                }
            },
            "conflict_checks": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "id": {"type": "string"},
                        "description": {"type": "string"},
                        "resolved": {"type": "boolean"}
                    }
                }
            },
            "end_condition": {"type": "string"}
        }
    })
}

/// Build a [`WriterRequest`] for the 2-stage path. The Writer is given the
/// same prompt context plus a digest of the validated plan for attestation.
fn build_writer_request(
    generation_id: Uuid,
    pack: &StoryPack,
    game: &GameState,
    player_action: Option<&ParsedAction>,
    plan: &DirectorPlan,
    plan_digest: String,
) -> WriterRequest {
    let bundle = build_prompt(pack, game, &game.history, player_action);
    let mut system = bundle.system;
    system.push_str("\n\n# Writer stage override\n");
    system.push_str(&pack.prompts.writer);
    system.push_str(
        "\nThis is the Writer stage. Follow the validated plan below exactly. Stream only player-visible Korean narration; do not emit a new patch, choices, JSON, or planning text.",
    );
    let mut user = bundle.user;
    user.push_str("\n\n# Validated Director plan (engine-authorized)\n");
    user.push_str(&story_model::serde_json::to_string(plan).unwrap_or_else(|_| "{}".to_string()));
    user.push_str("\nplan_digest: ");
    user.push_str(&plan_digest);
    let messages = vec![
        story_model::ChatMessage {
            role: "system".to_string(),
            content: system,
        },
        story_model::ChatMessage {
            role: "user".to_string(),
            content: user,
        },
    ];
    WriterRequest {
        generation_id,
        messages,
        model: "mock".to_string(),
        temperature: 0.85,
        top_p: 0.92,
        top_k: 40,
        // Rich Korean narration (min_narration_chars is in the thousands) needs
        // well over the old 1800-token cap. The live provider overrides this
        // with the operator's `max_tokens`; this default only binds callers
        // that bypass that override (mock, tests).
        max_tokens: 8192,
        plan_digest,
    }
}

/// Stable lowercase-hex SHA-256 digest of the canonical JSON serialization of
/// `plan`. Stamped onto the [`WriterRequest`] so the host can attest the
/// streamed narration belongs to a confirmed plan. `sha2` is already a
/// `story-core` dependency (used by [`build_prompt`]).
fn plan_digest(plan: &DirectorPlan) -> String {
    let bytes = story_model::serde_json::to_vec(plan).unwrap_or_default();
    let mut hasher = sha2::Sha256::new();
    sha2::Digest::update(&mut hasher, &bytes);
    hex_lower(sha2::Digest::finalize(hasher).as_slice())
}

/// Lowercase-hex encode a byte slice without pulling in a `hex` crate. Kept
/// in sync with the private helper in [`prompt_context`].
fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

// ---------------------------------------------------------------------------
// error mapping
// ---------------------------------------------------------------------------

fn domain_error_view(err: &CoreError) -> DomainErrorView {
    DomainErrorView {
        code: err.reason_code().unwrap_or("core_error").to_string(),
        title_ko: "생성 실패".to_string(),
        message_ko: err.to_string(),
        recoverable: true,
    }
}

fn clone_state(state: &EngineState) -> EngineState {
    EngineState {
        game: state.game.clone(),
        pack_metadata: state.pack_metadata.clone(),
        pending: state.pending.clone(),
        retry_pending: state.retry_pending.clone(),
        lineage: state.lineage.clone(),
        checkpoints: state.checkpoints.clone(),
        audit_tail: state.audit_tail.clone(),
        autosave_on_accept: state.autosave_on_accept,
        use_director_writer: state.use_director_writer,
        narration_language: state.narration_language,
        lorebook_override: state.lorebook_override.clone(),
        suggested_action: state.suggested_action.clone(),
        variant_pool: state.variant_pool.clone(),
        current_variants: state.current_variants.clone(),
        truncation: state.truncation,
        empty_side_result: state.empty_side_result,
        quality_pressure: state.quality_pressure,
        last_narration_quality: state.last_narration_quality.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Checkpoint, EngineState, apply_resolved_ending, director_plan_json_schema,
        generated_turn_json_schema, reduce_restore_checkpoint, turn_digest,
        upsert_current_checkpoint, validated_turn_digest,
    };
    use story_model::chrono::Utc;
    use story_model::uuid::Uuid;
    use story_model::{
        ConditionExpr, EndingDef, HistoryEntry, StatePatch, StoryRules, TurnSummary,
    };

    #[test]
    fn turn_schema_closes_reference_maps_when_the_pack_defines_nothing() {
        // A pack with empty registries cannot accept ANY key in the
        // corresponding patch maps; the schema must say so instead of
        // inviting keys the validator would have to drop.
        let rules = StoryRules::minimal();
        assert!(rules.strings.is_empty());
        let schema = generated_turn_json_schema(3, &rules, false);
        let patch = &schema["properties"]["state_patch"]["properties"];
        assert_eq!(patch["set_strings"]["maxProperties"], 0);
        assert_eq!(patch["set_flags"]["maxProperties"], 0);
        assert_eq!(patch["number_delta"]["maxProperties"], 0);
        assert_eq!(patch["inventory_delta"]["maxProperties"], 0);
        assert_eq!(patch["add_events"]["maxItems"], 0);
        assert_eq!(
            patch["affection_delta"]["maxProperties"], 0,
            "no characters"
        );
    }

    #[test]
    fn turn_schema_keeps_reference_maps_open_when_registries_have_entries() {
        let mut rules = StoryRules::minimal();
        rules.allowed_flags.insert("met_namu".to_string());
        rules.strings.insert(
            "address_form".to_string(),
            story_model::StringVarDef {
                id: "address_form".to_string(),
                max_len: 8,
                allowed: None,
            },
        );
        let schema = generated_turn_json_schema(3, &rules, true);
        let patch = &schema["properties"]["state_patch"]["properties"];
        assert_eq!(patch["set_strings"]["maxProperties"], 12);
        assert_eq!(patch["set_flags"]["maxProperties"], 12);
        assert_eq!(patch["affection_delta"]["maxProperties"], 12);
    }

    #[test]
    fn director_schema_closes_reference_maps_when_the_pack_defines_nothing() {
        let rules = StoryRules::minimal();
        let schema = director_plan_json_schema(3, &rules, false);
        let patch = &schema["properties"]["proposed_patch"]["properties"];
        assert_eq!(patch["set_strings"]["maxProperties"], 0);
        assert_eq!(patch["add_events"]["maxItems"], 0);
    }

    #[test]
    fn turn_digest_prefers_interpretation_then_falls_back_to_first_clause() {
        assert_eq!(
            turn_digest(
                "비가 그쳤다. 유나가 찻잔을 내려놓는다.",
                Some("유나가 거리를 둔 채 창 밖을 본다")
            ),
            "유나가 거리를 둔 채 창 밖을 본다"
        );
        // No interpretation → narration's first clause.
        assert_eq!(
            turn_digest("비가 그쳤다. 유나가 찻잔을 내려놓는다.", None),
            "비가 그쳤다"
        );
        // Blank interpretation is treated as absent.
        assert_eq!(turn_digest("비가 그쳤다.", Some("   ")), "비가 그쳤다");
    }

    #[test]
    fn resolved_ending_is_appended_to_narration_and_closes_choices() {
        let mut pack = crate::tests_support::sample_pack();
        pack.rules.endings.insert(
            "ending-test".to_string(),
            EndingDef {
                id: "ending-test".to_string(),
                condition: ConditionExpr::All { children: vec![] },
                label: "다시 시작되는 관계".to_string(),
            },
        );
        let mut draft = crate::tests_support::valid_draft(story_model::uuid::Uuid::nil(), 0);
        apply_resolved_ending(
            &mut draft.narration,
            &mut draft.choices,
            Some("ending-test"),
            &pack,
        );
        assert!(draft.narration.contains("[엔딩] 다시 시작되는 관계"));
        assert!(draft.choices.is_empty());
    }

    fn summary(interpretation: &str, sources: Vec<Uuid>) -> TurnSummary {
        TurnSummary {
            facts: vec!["현재 장면의 사실".to_string()],
            unresolved: Vec::new(),
            relationship_changes: Vec::new(),
            knowledge_changes: Vec::new(),
            interpretation: Some(interpretation.to_string()),
            address_form_changes: Vec::new(),
            important_player_actions: Vec::new(),
            source_history_ids: sources,
        }
    }

    fn history_entry(id: Uuid) -> HistoryEntry {
        HistoryEntry {
            id,
            turn: 1,
            scene_id: "scene".to_string(),
            created_at: Utc::now(),
            narration: "비가 그쳤다. 유나가 창밖을 본다.".to_string(),
            player_action: None,
            choices: Vec::new(),
            applied_patch: StatePatch::default(),
            generation_id: Uuid::new_v4(),
            narration_source_en: None,
            media: None,
        }
    }

    #[test]
    fn summary_without_source_is_anchored_to_current_history() {
        let history = [history_entry(Uuid::new_v4())];
        let digest = validated_turn_digest(
            &history[0].narration,
            &summary("현재 장면의 의미", Vec::new()),
            &history,
        );
        assert_eq!(digest, "현재 장면의 의미");
    }

    #[test]
    fn unsourced_summary_is_discarded_from_recent_arc() {
        let history = [history_entry(Uuid::new_v4())];
        let digest = validated_turn_digest(
            &history[0].narration,
            &summary("오염된 장기 기억", vec![Uuid::new_v4()]),
            &history,
        );
        assert_eq!(digest, "비가 그쳤다");
    }

    #[test]
    fn checkpoint_upsert_makes_restore_use_refreshed_state() {
        let pack = crate::tests_support::sample_pack();
        let mut state = EngineState::initial(&pack);
        let generation_id = Uuid::new_v4();
        state.game.turn = 1;
        state.game.stable_generation_id = Some(generation_id);
        let checkpoint_id = Uuid::new_v4();
        state.checkpoints.push(Checkpoint {
            id: checkpoint_id,
            game: state.game.clone(),
        });

        let mut refreshed = state.game.clone();
        refreshed.revision = 7;
        upsert_current_checkpoint(&mut state.checkpoints, &refreshed);
        let restored = reduce_restore_checkpoint(&state, &pack, checkpoint_id);
        assert_eq!(restored.state.game.revision, 7);
        assert_eq!(restored.state.checkpoints.len(), 1);
    }
}
