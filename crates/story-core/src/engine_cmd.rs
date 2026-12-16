//! Engine command / effect boundary types (ST-020).
//!
//! These are the Elm-style messages that flow into [`crate::engine::reduce`]
//! ([`EngineCommand`]) and the side-effect descriptions that flow out
//! ([`EngineEffect`]). The engine is pure: it **describes** work (request a
//! generation, publish a view, surface an error) but performs no HTTP / FS /
//! UI itself (ADR-003). The host app (`apps/storytui`) interprets the effects.
//!
//! See `engine.rs` for [`crate::engine::EngineState`], [`crate::engine::Transition`],
//! and the [`crate::engine::reduce`] function.

use story_model::uuid::Uuid;
use story_model::{
    AppViewModel, DirectorPlan, DirectorRequest, DomainErrorView, GeneratedTurnDraft,
    LorebookEntry, MediaCue, ParsedAction, TranslationRequest, TurnRequest, WriterFinish,
    WriterRequest,
};

/// A user / host intent handed to the engine. The engine validates each
/// command against its current state and returns a [`crate::engine::Transition`].
#[derive(Clone, Debug, PartialEq)]
pub enum EngineCommand {
    /// Initialize a fresh game from the pack and request the opening turn's
    /// choices. Idempotent over the pack: rebuilds `game` from
    /// `pack.metadata.initial_state` + characters.
    StartNewGame,
    /// The player selected a choice. `choice_id` must match one of the current
    /// view's choices; rejected if a generation is already in flight.
    SubmitChoice {
        /// Id of the chosen [`story_model::Choice`].
        choice_id: String,
    },
    /// The player typed free text (parsed into a [`ParsedAction`] by the
    /// rule-based parser). Behaves like [`SubmitChoice`]: requires no pending
    /// generation, snapshots a checkpoint, and requests a generation whose
    /// prompt carries the parsed action + the player-sovereignty clause.
    /// `action` is boxed to keep this variant cheap relative to
    /// [`EngineCommand::AcceptGeneration`].
    SubmitFreeAction {
        /// The parsed free-text action. `original_text` is forwarded verbatim
        /// into the prompt; the engine never paraphrases it.
        action: Box<ParsedAction>,
    },
    /// Re-roll the in-flight generation for the current turn: cancels the
    /// pending generation and re-requests from the SAME checkpoint with a fresh
    /// `generation_id` (recorded in the turn's lineage). The previously
    /// committed turn is NOT touched. No-op when no generation is pending.
    RegenerateCurrentTurn,
    /// Regenerate only the currently offered choices. Used by the automatic
    /// fun-quality repair and the player-facing `R` shortcut. The accepted
    /// narration and state patch remain unchanged.
    RegenerateChoices,
    /// Restore a prior committed-state checkpoint (kept in the engine's
    /// in-memory checkpoint ring). Clears any pending generation. No-op when
    /// `checkpoint_id` does not match a stored checkpoint.
    RestoreCheckpoint {
        /// Id of the checkpoint to restore (one of `EngineState::checkpoints`).
        checkpoint_id: Uuid,
    },
    /// A generation completed. The draft's `generation_id` must match the
    /// pending one; a mismatch (or no pending generation) is a late/stale
    /// response and is silently discarded with no state change.
    AcceptGeneration {
        /// The draft returned by the provider (boxed to keep the enum cheap;
        /// `GeneratedTurnDraft` carries narration + choices + a patch).
        draft: Box<GeneratedTurnDraft>,
    },
    /// A provider request failed after the engine emitted a generation effect.
    /// The host supplies a sanitized, player-facing error; the engine restores
    /// the pre-generation checkpoint and publishes it without mutating history.
    ProviderFailed {
        generation_id: Uuid,
        error: DomainErrorView,
    },
    /// (EN-first pipeline) The translation pass completed. Valid only while the
    /// pending generation holds a stashed untranslated draft
    /// ([`PendingGeneration::awaiting_translation`] carries work for this
    /// `generation_id`): the engine pairs the English original with `text`
    /// (Korean) and re-enters the normal accept path — quality gates, patch,
    /// commit. A mismatched/unknown id or a duplicate callback is silently
    /// discarded with no state change (late-discard semantics identical to
    /// [`Self::AcceptGeneration`]).
    AcceptTranslation {
        /// Id of the stashed generation this translation belongs to.
        generation_id: Uuid,
        /// The translated narration verbatim (player language).
        text: String,
    },
    /// (EN-first pipeline) The translation pass failed. The engine restores the
    /// stashed draft and commits the turn with the English narration as-is
    /// (intended graceful degradation — the turn is NOT lost), records a
    /// `translation_degraded` audit entry, and clears the stash so nothing
    /// hangs. Same late-discard guards as [`Self::AcceptTranslation`].
    TranslationFailed {
        /// Id of the stashed generation whose translation failed.
        generation_id: Uuid,
        /// Host-sanitized failure reason (bounded by the engine when audited).
        reason: String,
    },
    /// (W10 2-stage path, ST-033) Director generation completed. The engine
    /// validates + dry-runs `plan`; on rejection the Writer is NEVER called
    /// (the host sees [`crate::engine_cmd::EngineEffect::ShowRecoverableError`]).
    /// `generation_id` must match the pending one; a mismatch is silently
    /// discarded (late-discard semantics identical to [`Self::AcceptGeneration`]).
    /// No-op when the engine is on the MVP single-call path.
    AcceptDirectorPlan {
        /// The pending generation id this Director plan belongs to.
        generation_id: Uuid,
        /// The Director's structural plan (boxed to keep the enum cheap).
        plan: Box<DirectorPlan>,
    },
    /// (W10 2-stage path, ST-034) Writer stream completed. `finish.full_text`
    /// is the finalized narration (the engine runs the lint pass; partial /
    /// pre-`[DONE]` text never reaches this command). The engine commits the
    /// previously-validated Director plan's patch + choices with the Writer's
    /// narration. Late-discard on `generation_id` mismatch; no-op on the MVP
    /// single-call path.
    AcceptWriterFinish {
        /// The aggregated Writer finish returned by the provider.
        finish: Box<WriterFinish>,
    },
    /// Cancel an in-flight generation. Restores the checkpoint if the id
    /// matches; otherwise a no-op.
    CancelGeneration {
        /// Id of the generation to cancel.
        generation_id: Uuid,
    },
    /// The Director stage failed to produce a usable plan (e.g. the model could
    /// not emit valid JSON). The engine re-issues the SAME turn as a single-pass
    /// [`EngineEffect::RequestGeneration`] so the player is never blocked on a
    /// weak Director model — graceful degradation to the MVP path. No-op when no
    /// matching pending generation exists. The host only dispatches this on a
    /// Director `InvalidGeneration`; a subsequent single-pass failure surfaces a
    /// normal error (no fallback loop).
    FallbackToSinglePass {
        /// Id of the Director generation that failed (reused for the fallback).
        generation_id: Uuid,
    },
    /// Dismiss the current error overlay.
    DismissError,
    /// (Side-generation family) Extend the LAST COMMITTED turn's narration
    /// with a model continuation. No new turn is opened and no new checkpoint
    /// is pushed: choices and the applied state patch stay exactly as they
    /// are, and the response is accepted through the normal
    /// [`EngineCommand::AcceptGeneration`] flow (narration only) so autosave
    /// persists the extended prose. Ignored while a generation is in flight
    /// or an error overlay is up, and when nothing is committed yet.
    /// Recorded media cues survive: the continuation is appended after a
    /// blank line, so every existing paragraph keeps its index.
    ContinueNarration,
    /// (Side-generation family) Ask the model for a one-sentence suggested
    /// PLAYER action (Korean). Commits nothing: the suggestion is stored on
    /// [`crate::engine::EngineState`] for the host to collect via
    /// `EngineState::take_suggested_action` — sending it remains the
    /// player's decision. Ignored while a generation is in flight or an
    /// error overlay is up.
    SuggestAction,
    /// (Side-generation family) Ask the model for one group-conversation
    /// scene bit in which two or more cast members talk to each other in the
    /// `이름: "대사"` line format. Accepted exactly like a continuation: the
    /// narration is appended to the LAST COMMITTED turn, no new turn and no
    /// checkpoint push, and the draft's choices/state patch are discarded —
    /// a scene never changes relationship state (explicit limitation:
    /// only committed player turns move the meters). Requires a committed
    /// turn; ignored while a generation is in flight or an error overlay
    /// is up.
    GroupScene,
    /// Hot-replace the pack's active lorebook entries for the rest of the
    /// session (in-engine override; the pack file is untouched and the view
    /// does not change). The NEXT turn's prompt matches against the new
    /// entries. Ignored while a generation is in flight (same ignore rule as
    /// the loading gate); a fresh [`EngineCommand::StartNewGame`] reverts to
    /// pack canon.
    SetLorebookEntries {
        /// The replacement entry set (full book contents, not a diff).
        entries: Vec<LorebookEntry>,
    },
    /// Rotate the LAST committed turn's narration through its stored variant
    /// list (wrapping). Variants are the narrations of earlier attempts for
    /// that turn discarded by undo (session memory only — a restart drops
    /// them). Identity while a generation is in flight or an error overlay
    /// is up, when the current turn has no variant list, or when that list
    /// holds a single narration. On rotation the view narration is replaced,
    /// the current-turn rewind snapshot is upserted, and the autosave effect
    /// re-fires so the shown variant is persisted (same discipline as a
    /// continue accept). Cues on the turn are invalidated to `Some([])` like
    /// an edit: the variant pool stores prose only, so no cue can follow a
    /// variant in or out.
    CycleTurnVariant {
        /// Step through the list: `1` forward, `-1` back; wraps at the ends.
        delta: i32,
    },
    /// Replace the narration prose of a committed history entry. Display and
    /// prompt text only — choices and the applied state patch are untouched
    /// (the player is correcting model prose, not rewriting world state).
    /// Identity while a generation is in flight or an error overlay is up,
    /// when `entry_id` is unknown, or when `narration` is empty after trim.
    /// On success the view is republished, the current-turn checkpoint is
    /// upserted, and autosave re-fires so the edit survives a restart.
    /// Cues recorded on the edited entry described prose that no longer
    /// exists, so they are invalidated to `Some([])` (a recorded no-match,
    /// never `None` — the engine does not re-search; the host may issue a
    /// fresh [`Self::SetTurnMedia`]). An entry with no recorded selection
    /// stays `None`.
    EditHistoryNarration {
        /// [`story_model::HistoryEntry::id`] of the turn to edit.
        entry_id: Uuid,
        /// Replacement narration (player-authored; may be multi-line).
        narration: String,
    },
    /// Truncate history from the selected entry forward by restoring the
    /// checkpoint whose `game.turn == entry.turn - 1`. Same consistency as a
    /// multi-step undo: flags, patches, and later turns all roll back with
    /// the snapshot. Identity when the entry is missing, when `turn <= 1`
    /// (opening is not deletable — use New Game), when no matching
    /// checkpoint remains in the ring, or while loading/error.
    DeleteHistoryFrom {
        /// [`story_model::HistoryEntry::id`] of the first turn to drop.
        entry_id: Uuid,
    },
    /// Record the media cues of the LATEST committed turn, replacing whatever
    /// it held: the host's automatic selection reporting its result (an
    /// empty list records a deliberate no-match), or a player's manual hide /
    /// replace. `entry_id` and `generation_id` must both match that entry, so
    /// a selection computed for a turn that was since undone and regenerated
    /// is dropped. Identity (no state change, no effects) while a generation
    /// other than a choice-only refresh is in flight or an error overlay is up, on a stale target, when
    /// nothing is committed yet, and when the entry already holds exactly
    /// these cues. An invalid cue list (`story_model::timeline::validate_media`
    /// against the entry's paragraph count) is an `Err`, not a silent drop —
    /// it is a host bug, not a race. On an actual change the cues are stored
    /// in paragraph order, `revision` bumps, the current-turn checkpoint is
    /// upserted so undo and the save's undo ring agree with history, and the
    /// view is republished followed by the autosave effect.
    SetTurnMedia {
        /// [`story_model::HistoryEntry::id`] of the latest committed turn.
        entry_id: Uuid,
        /// [`story_model::HistoryEntry::generation_id`] the selection ran for.
        generation_id: Uuid,
        /// The complete replacement cue list (empty = no match / all hidden
        /// by removal).
        media: Vec<MediaCue>,
    },
    /// The host is quitting. The engine returns the current state unchanged;
    /// terminal teardown is the host's responsibility.
    Quit,
}

/// A side-effect the engine *describes* but does not execute. The host app
/// interprets this list (e.g. calls the provider for [`RequestGeneration`],
/// hands [`PublishView`] to the TUI renderer).
#[derive(Clone, Debug, PartialEq)]
pub enum EngineEffect {
    /// Call the provider with `request`. The host feeds the result back as
    /// [`EngineCommand::AcceptGeneration`].
    RequestGeneration {
        /// The pending generation id this request belongs to.
        generation_id: Uuid,
        /// The assembled prompt + sampling parameters.
        request: TurnRequest,
    },
    /// (W10 2-stage path, ST-033) Call the provider's Director path. The host
    /// invokes `provider.direct(request, cancel)` and feeds the result back as
    /// [`EngineCommand::AcceptDirectorPlan`]. Only emitted when
    /// [`crate::engine::EngineState::use_director_writer`] is `true`.
    RequestDirector {
        /// The pending generation id this request belongs to.
        generation_id: Uuid,
        /// The assembled Director prompt + sampling parameters.
        request: DirectorRequest,
    },
    /// (W10 2-stage path, ST-034) Call the provider's Writer streaming path.
    /// The host invokes `provider.write_stream(request, sink, cancel)`, drives
    /// [`story_model::WriterEvent::Chunk`]s to the renderer, and feeds the
    /// final aggregated text back as [`EngineCommand::AcceptWriterFinish`].
    RequestWriter {
        /// The pending generation id this request belongs to.
        generation_id: Uuid,
        /// The assembled Writer prompt + sampling parameters.
        request: WriterRequest,
    },
    /// (EN-first pipeline) Call the provider's translation path for the
    /// stashed EN draft. The host invokes `provider.translate` (or
    /// `provider.translate_stream` when streaming is enabled and advertised)
    /// and feeds the translated prose back as
    /// [`EngineCommand::AcceptTranslation`]; a failure goes back as
    /// [`EngineCommand::TranslationFailed`] (the turn still commits with the
    /// English narration — graceful degradation). Only emitted while
    /// [`crate::engine::EngineState::narration_language`] is
    /// [`crate::engine::NarrationLanguage::EnTranslate`].
    RequestTranslation {
        /// The pending generation id whose stashed draft this translates.
        generation_id: Uuid,
        /// The engine-authored translation prompt + output cap.
        request: TranslationRequest,
    },
    /// Render this view. The latest published view is what the player sees.
    /// (Boxed: `AppViewModel` carries narration + choices + status, large
    /// enough to dominate the enum discriminant.)
    PublishView(Box<AppViewModel>),
    /// Surface a recoverable error. Always co-emitted with a [`PublishView`]
    /// showing the error overlay so the view stays self-contained.
    ShowRecoverableError(DomainErrorView),
    /// Persist the engine's stable state to `slot_id`. Emitted after each
    /// accepted turn when `EngineState::autosave_on_accept` is enabled
    /// (default). The host executes this by calling
    /// `SaveStore::save(state.snapshot_payload().into_envelope(...))`. The
    /// engine NEVER touches the filesystem itself (ADR-003).
    PersistStableState {
        /// Slot id to write (default `"autosave"`).
        slot_id: String,
        /// Player-facing description (e.g. `"턴 3 — 카페 나무"`).
        description: Option<String>,
    },
}
