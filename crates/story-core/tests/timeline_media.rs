//! Timeline media (`EngineCommand::SetTurnMedia`) at the command/effect
//! boundary: what the reducer accepts, what it declines, how recorded cues
//! travel through undo / save / load, and how prose replacements treat them.
//!
//! The paragraph projection itself (`paragraphs`, `validate_media`,
//! `paragraph_blocks`) is covered by `story-model`; here it is only driven
//! through the engine with the hand-authored `tests_support` pack.

use story_core::engine::{AUTOSAVE_SLOT, EngineState, Transition, build_view, reduce};
use story_core::engine_cmd::{EngineCommand, EngineEffect};
use story_core::error::{CoreError, ENGINE_INVALID_MEDIA_CUE};
use story_core::tests_support::{sample_pack, valid_draft};
use story_model::timeline::{MAX_ALT_CHARS, MAX_ASSET_ID_CHARS, MAX_MEDIA_CUES};
use story_model::uuid::Uuid;
use story_model::{
    Choice, DomainErrorView, GeneratedTurnDraft, HistoryEntry, MediaCue, RiskLevel, SavePayload,
    StatePatch, StoryPack, TurnSummary,
};

const OPENING: &str = "비가 그쳤다.\n\n유나가 찻잔을 내려놓는다.\n\n\n창밖은 아직 흐렸다.";
const SECOND: &str = "유나가 웃는다.\n\n찻잔이 식는다.";
const SECOND_RETRY: &str = "유나가 핸드폰을 내려놓는다.\n\n찻잔은 아직 따뜻하다.";
const CONTINUATION: &str = "유나가 창가로 걸어간다.\n\n빗소리가 멀어진다.";

// ---------------------------------------------------------------------------
// fixtures
// ---------------------------------------------------------------------------

fn start(pack: &StoryPack) -> (EngineState, Uuid) {
    let init = EngineState::initial(pack);
    let t = reduce(&init, EngineCommand::StartNewGame, pack).expect("start");
    let gid = t
        .effects
        .iter()
        .find_map(|e| match e {
            EngineEffect::RequestGeneration { generation_id, .. } => Some(*generation_id),
            _ => None,
        })
        .expect("StartNewGame emits RequestGeneration");
    (t.state, gid)
}

/// Accept `narration` for the pending generation; asserts the turn committed
/// outright (no repair / refresh loop).
fn accept(state: &EngineState, pack: &StoryPack, gid: Uuid, narration: &str) -> Transition {
    let mut draft = valid_draft(gid, 1);
    draft.narration = narration.to_string();
    let t = reduce(
        state,
        EngineCommand::AcceptGeneration {
            draft: Box::new(draft),
        },
        pack,
    )
    .expect("accept");
    assert!(t.state.pending.is_none(), "the turn committed outright");
    t
}

/// Turn 1 committed with [`OPENING`] (three paragraphs).
fn committed(pack: &StoryPack) -> EngineState {
    let (state, gid) = start(pack);
    accept(&state, pack, gid, OPENING).state
}

/// Commit a second turn with [`SECOND`] on top of `state` (an idle turn-1
/// state).
fn with_second_turn(state: &EngineState, pack: &StoryPack) -> EngineState {
    with_second_turn_narrated(state, pack, SECOND)
}

fn with_second_turn_narrated(
    state: &EngineState,
    pack: &StoryPack,
    narration: &str,
) -> EngineState {
    let submitted = reduce(
        state,
        EngineCommand::SubmitChoice {
            choice_id: "choice-0".to_string(),
        },
        pack,
    )
    .expect("submit");
    let gid = submitted.state.pending.as_ref().unwrap().generation_id;
    accept(&submitted.state, pack, gid, narration).state
}

fn side_draft(generation_id: Uuid, narration: &str) -> GeneratedTurnDraft {
    GeneratedTurnDraft {
        generation_id,
        narration: narration.to_string(),
        choices: Vec::new(),
        proposed_patch: StatePatch::default(),
        summary: TurnSummary {
            facts: vec![],
            unresolved: vec![],
            relationship_changes: vec![],
            knowledge_changes: vec![],
            interpretation: None,
            address_form_changes: vec![],
            important_player_actions: vec![],
            source_history_ids: vec![],
        },
        usage: None,
        narration_source_en: None,
    }
}

fn interesting_choices() -> Vec<Choice> {
    [
        (
            "fresh-relationship",
            "지금 떠났던 이유를 솔직하게 묻는다",
            "거절 가능성을 감수하고 관계의 핵심 질문에 답을 요구한다",
            "회피하던 이별의 이유와 두 사람의 거리를 시험한다",
        ),
        (
            "fresh-evidence",
            "찢긴 승차권의 날짜를 함께 확인한다",
            "말과 맞지 않는 구체적인 시간 단서를 확인한다",
            "과거의 설명에서 어긋난 날짜 하나를 확인한다",
        ),
        (
            "fresh-situation",
            "막차 전에 강변 전시로 함께 이동하자고 제안한다",
            "남은 시간을 걸고 장소와 대화 조건을 바꾼다",
            "제안을 받아들이는지에 따라 다음 장소와 대화 시간이 달라진다",
        ),
    ]
    .into_iter()
    .map(|(id, label, intent, preview)| Choice {
        id: id.to_string(),
        label: label.to_string(),
        intent: intent.to_string(),
        tone: None,
        target: None,
        risk: RiskLevel::Safe,
        hidden_requirements: vec![],
        preview: Some(preview.to_string()),
    })
    .collect()
}

fn hash(seed: char) -> String {
    std::iter::repeat_n(seed, 64).collect()
}

fn cue(paragraph: u32, asset_id: &str) -> MediaCue {
    MediaCue {
        paragraph,
        asset_id: asset_id.to_string(),
        content_hash: hash('a'),
        alt: String::new(),
        hidden: false,
    }
}

fn ids(state: &EngineState) -> (Uuid, Uuid) {
    let entry = state.game.history.last().expect("a committed turn");
    (entry.id, entry.generation_id)
}

/// `SetTurnMedia` against the latest committed turn.
fn set_media(
    state: &EngineState,
    pack: &StoryPack,
    media: Vec<MediaCue>,
) -> Result<Transition, CoreError> {
    let (entry_id, generation_id) = ids(state);
    set_media_for(state, pack, entry_id, generation_id, media)
}

fn set_media_for(
    state: &EngineState,
    pack: &StoryPack,
    entry_id: Uuid,
    generation_id: Uuid,
    media: Vec<MediaCue>,
) -> Result<Transition, CoreError> {
    reduce(
        state,
        EngineCommand::SetTurnMedia {
            entry_id,
            generation_id,
            media,
        },
        pack,
    )
}

fn latest_media(state: &EngineState) -> Option<Vec<MediaCue>> {
    state
        .game
        .history
        .last()
        .and_then(|entry| entry.media.clone())
}

fn asset_ids(cues: &[MediaCue]) -> Vec<&str> {
    cues.iter().map(|cue| cue.asset_id.as_str()).collect()
}

fn blocks_of(entry: &HistoryEntry) -> Vec<(u32, &str, Option<&str>)> {
    story_model::timeline::paragraph_blocks(entry)
        .into_iter()
        .map(|block| {
            (
                block.paragraph,
                block.text,
                block.media.map(|cue| cue.asset_id.as_str()),
            )
        })
        .collect()
}

fn current_turn_snapshot(state: &EngineState) -> &HistoryEntry {
    let turn = state.game.turn;
    state
        .checkpoints
        .iter()
        .find(|checkpoint| checkpoint.game.turn == turn)
        .expect("current-turn snapshot")
        .game
        .history
        .last()
        .expect("snapshot entry")
}

fn assert_publish_view_present(t: &Transition) {
    assert!(
        t.effects
            .iter()
            .any(|e| matches!(e, EngineEffect::PublishView(_))),
        "expected a PublishView effect, got {:?}",
        t.effects
    );
}

fn assert_persist_follows_publish(t: &Transition) {
    assert!(
        matches!(t.effects.first(), Some(EngineEffect::PublishView(_))),
        "the view is republished first: {:?}",
        t.effects
    );
    assert!(
        t.effects.iter().any(|effect| matches!(
            effect,
            EngineEffect::PersistStableState { slot_id, .. } if slot_id == AUTOSAVE_SLOT
        )),
        "autosave must follow an actual media change: {:?}",
        t.effects
    );
}

fn assert_identity(t: &Transition, before: &EngineState) {
    assert!(
        t.effects.is_empty(),
        "identity emits no effects: {:?}",
        t.effects
    );
    assert_eq!(
        serde_json::to_value(&t.state.game).unwrap(),
        serde_json::to_value(&before.game).unwrap(),
        "identity leaves the game state untouched"
    );
    assert_eq!(
        t.state.checkpoints.len(),
        before.checkpoints.len(),
        "identity touches no checkpoint"
    );
}

// ---------------------------------------------------------------------------
// recording a selection
// ---------------------------------------------------------------------------

#[test]
fn set_turn_media_records_cues_in_paragraph_order_and_persists() {
    let pack = sample_pack();
    let state = committed(&pack);
    assert_eq!(latest_media(&state), None, "a fresh turn is unselected");
    let (entry_id, generation_id) = ids(&state);
    let before_rev = state.game.revision;

    let t =
        set_media(&state, &pack, vec![cue(2, "tea-cold"), cue(0, "cafe-rain")]).expect("record");
    let entry = &t.state.game.history[0];
    assert_eq!(
        entry.media.as_deref().map(asset_ids),
        Some(vec!["cafe-rain", "tea-cold"]),
        "stored in paragraph order regardless of submission order"
    );
    assert_eq!(entry.id, entry_id, "the entry identity is untouched");
    assert_eq!(entry.generation_id, generation_id);
    assert_eq!(entry.narration, OPENING, "the prose is untouched");
    assert!(
        t.state.game.revision > before_rev,
        "an actual change bumps the revision"
    );
    assert!(t.audit.is_empty(), "no patch was applied");
    assert_publish_view_present(&t);
    assert_persist_follows_publish(&t);
    assert_eq!(
        t.state.checkpoints.len(),
        state.checkpoints.len(),
        "no new rewind target"
    );
    assert_eq!(
        current_turn_snapshot(&t.state).media,
        entry.media,
        "the ring snapshot sees the recorded cues"
    );
    let payload = t.state.snapshot_payload();
    assert_eq!(payload.history[0].media, entry.media);
    assert_eq!(payload.stable_state.history[0].media, entry.media);
    assert_eq!(payload.undo_stack[0].history[0].media, entry.media);

    assert_eq!(
        blocks_of(entry),
        vec![
            (0, "비가 그쳤다.", Some("cafe-rain")),
            (1, "유나가 찻잔을 내려놓는다.", None),
            (2, "창밖은 아직 흐렸다.", Some("tea-cold")),
        ]
    );
    let blocks = story_model::timeline::paragraph_blocks(entry);
    assert_eq!(
        blocks[2].id,
        story_model::timeline::paragraph_block_id(1, "scene-1", generation_id, 2)
    );
}

#[test]
fn set_turn_media_empty_list_records_a_no_match_once() {
    let pack = sample_pack();
    let state = committed(&pack);

    let first = set_media(&state, &pack, vec![]).expect("no-match");
    assert_eq!(
        latest_media(&first.state),
        Some(vec![]),
        "None → Some([]) is an actual change"
    );
    assert_publish_view_present(&first);
    assert_persist_follows_publish(&first);
    assert_eq!(current_turn_snapshot(&first.state).media, Some(vec![]));

    let again = set_media(&first.state, &pack, vec![]).expect("repeat no-match");
    assert_identity(&again, &first.state);
}

#[test]
fn set_turn_media_replaces_hides_and_ignores_an_identical_selection() {
    let pack = sample_pack();
    let state = committed(&pack);

    let replaced = set_media(&state, &pack, vec![cue(1, "cafe-cup")]).expect("replace");
    assert_eq!(
        latest_media(&replaced.state).as_deref().map(asset_ids),
        Some(vec!["cafe-cup"])
    );
    assert_persist_follows_publish(&replaced);

    let mut hidden = cue(1, "cafe-cup");
    hidden.hidden = true;
    let hid = set_media(&replaced.state, &pack, vec![hidden.clone()]).expect("hide");
    assert_eq!(
        latest_media(&hid.state),
        Some(vec![hidden.clone()]),
        "hiding keeps the cue recorded"
    );
    assert_persist_follows_publish(&hid);

    let same = set_media(&hid.state, &pack, vec![hidden]).expect("same");
    assert_identity(&same, &hid.state);

    let (first, second) = (cue(0, "cafe-rain"), cue(2, "tea-cold"));
    let two = set_media(&same.state, &pack, vec![first.clone(), second.clone()]).expect("two");
    let reordered = set_media(&two.state, &pack, vec![second, first]).expect("reordered");
    assert_identity(&reordered, &two.state);
}

// ---------------------------------------------------------------------------
// stale targets and non-idle state
// ---------------------------------------------------------------------------

#[test]
fn set_turn_media_is_identity_for_a_stale_entry_or_generation() {
    let pack = sample_pack();
    let state = with_second_turn(&committed(&pack), &pack);
    let (latest_id, latest_gen) = ids(&state);
    let (first_id, first_gen) = (
        state.game.history[0].id,
        state.game.history[0].generation_id,
    );
    assert_ne!((latest_id, latest_gen), (first_id, first_gen));

    let wrong_entry =
        set_media_for(&state, &pack, Uuid::nil(), latest_gen, vec![cue(0, "x")]).expect("wrong id");
    assert_identity(&wrong_entry, &state);

    let wrong_gen =
        set_media_for(&state, &pack, latest_id, Uuid::nil(), vec![cue(0, "x")]).expect("wrong gen");
    assert_identity(&wrong_gen, &state);

    let earlier =
        set_media_for(&state, &pack, first_id, first_gen, vec![cue(0, "x")]).expect("earlier turn");
    assert_identity(&earlier, &state);
    assert_eq!(earlier.state.game.history[0].media, None);
    assert_eq!(earlier.state.game.history[1].media, None);

    let stale_empty =
        set_media_for(&state, &pack, Uuid::nil(), Uuid::nil(), vec![]).expect("stale empty");
    assert_identity(&stale_empty, &state);
    assert_eq!(latest_media(&stale_empty.state), None);
}

#[test]
fn set_turn_media_is_identity_before_a_commit_and_while_loading_or_errored() {
    let pack = sample_pack();
    let (entry_id, generation_id) = (Uuid::nil(), Uuid::nil());

    let initial = EngineState::initial(&pack);
    let fresh =
        set_media_for(&initial, &pack, entry_id, generation_id, vec![cue(0, "x")]).expect("fresh");
    assert_identity(&fresh, &initial);

    let (state, gid) = start(&pack);
    let loading =
        set_media_for(&state, &pack, entry_id, generation_id, vec![cue(0, "x")]).expect("loading");
    assert_identity(&loading, &state);
    assert_eq!(loading.state.pending.as_ref().unwrap().generation_id, gid);

    let failed = reduce(
        &state,
        EngineCommand::ProviderFailed {
            generation_id: gid,
            error: DomainErrorView {
                code: "test".to_string(),
                title_ko: "t".to_string(),
                message_ko: "m".to_string(),
                recoverable: true,
            },
        },
        &pack,
    )
    .expect("provider failed");
    assert!(failed.state.retry_pending.is_some());
    let errored = set_media_for(
        &failed.state,
        &pack,
        entry_id,
        generation_id,
        vec![cue(0, "x")],
    )
    .expect("errored");
    assert_identity(&errored, &failed.state);
}

// ---------------------------------------------------------------------------
// validation
// ---------------------------------------------------------------------------

#[test]
fn set_turn_media_rejects_invalid_cues_with_the_reason_code() {
    let pack = sample_pack();
    let state = committed(&pack);
    assert_eq!(
        story_model::timeline::paragraphs(OPENING).len(),
        3,
        "the bound is the paragraph count, not the line count"
    );

    let mut uppercase = cue(0, "x");
    uppercase.content_hash = hash('A');
    let mut short = cue(0, "x");
    short.content_hash = "abc".to_string();
    let mut not_hex = cue(0, "x");
    not_hex.content_hash = hash('g');
    let blank = cue(0, "   ");
    let mut long_id = cue(0, "");
    long_id.asset_id = "a".repeat(MAX_ASSET_ID_CHARS + 1);
    let mut long_alt = cue(0, "x");
    long_alt.alt = "설명".repeat(MAX_ALT_CHARS / 2 + 1);

    let cases: Vec<(&str, Vec<MediaCue>)> = vec![
        ("paragraph 3", vec![cue(3, "x")]),
        ("paragraph", vec![cue(u32::MAX, "x")]),
        ("content hash", vec![uppercase]),
        ("content hash", vec![short]),
        ("content hash", vec![not_hex]),
        ("repeats paragraph 0", vec![cue(0, "x"), cue(0, "y")]),
        ("repeats asset id \"x\"", vec![cue(0, "x"), cue(1, "x")]),
        ("blank asset id", vec![blank]),
        ("asset id is", vec![long_id]),
        ("alt text is", vec![long_alt]),
    ];
    for (expected, media) in cases {
        let err = set_media(&state, &pack, media).expect_err("invalid cues are rejected");
        assert_eq!(err.reason_code(), Some(ENGINE_INVALID_MEDIA_CUE), "{err}");
        assert!(
            err.to_string().contains(expected),
            "the detail names the cause: {err}"
        );
    }
    assert_eq!(
        latest_media(&state),
        None,
        "a rejected list records nothing"
    );

    // The cap counts cues, so it needs a narration long enough to host them.
    let long_narration = (0..=MAX_MEDIA_CUES)
        .map(|index| format!("문단 {index}."))
        .collect::<Vec<_>>()
        .join("\n\n");
    let (pending, gid) = start(&pack);
    let long = accept(&pending, &pack, gid, &long_narration).state;
    let too_many: Vec<MediaCue> = (0..=MAX_MEDIA_CUES)
        .map(|paragraph| cue(paragraph as u32, &format!("asset-{paragraph}")))
        .collect();
    let err = set_media(&long, &pack, too_many).expect_err("too many");
    assert_eq!(err.reason_code(), Some(ENGINE_INVALID_MEDIA_CUE));
    assert!(
        err.to_string()
            .contains(&format!("at most {MAX_MEDIA_CUES}"))
    );

    let fitting: Vec<MediaCue> = (0..MAX_MEDIA_CUES)
        .map(|paragraph| cue(paragraph as u32, &format!("asset-{paragraph}")))
        .collect();
    let ok = set_media(&long, &pack, fitting.clone()).expect("fits");
    assert_eq!(latest_media(&ok.state), Some(fitting));
}

// ---------------------------------------------------------------------------
// prose replacements
// ---------------------------------------------------------------------------

#[test]
fn edit_history_narration_invalidates_recorded_cues_but_leaves_an_unselected_entry_alone() {
    let pack = sample_pack();
    let state = committed(&pack);
    let (entry_id, generation_id) = ids(&state);

    let with_cues = set_media(&state, &pack, vec![cue(0, "cafe-rain"), cue(2, "tea-cold")])
        .expect("record")
        .state;
    let edited = reduce(
        &with_cues,
        EngineCommand::EditHistoryNarration {
            entry_id,
            narration: "완전히 다른 한 문장입니다.".to_string(),
        },
        &pack,
    )
    .expect("edit");
    assert_eq!(
        latest_media(&edited.state),
        Some(vec![]),
        "cues that described the old prose become a recorded no-match, not `None`"
    );
    assert_eq!(current_turn_snapshot(&edited.state).media, Some(vec![]));

    let reselected = set_media(&edited.state, &pack, vec![cue(0, "cafe-rain")]).expect("reselect");
    assert_eq!(
        latest_media(&reselected.state).as_deref().map(asset_ids),
        Some(vec!["cafe-rain"]),
        "the entry keeps its ids, so a fresh selection for the new prose is accepted"
    );
    assert_eq!(ids(&reselected.state), (entry_id, generation_id));

    let edited_none = reduce(
        &state,
        EngineCommand::EditHistoryNarration {
            entry_id,
            narration: "또 다른 한 문장입니다.".to_string(),
        },
        &pack,
    )
    .expect("edit unselected");
    assert_eq!(
        latest_media(&edited_none.state),
        None,
        "an entry that was never selected stays available to automatic selection"
    );

    let no_match = set_media(&state, &pack, vec![]).expect("no-match").state;
    let edited_no_match = reduce(
        &no_match,
        EngineCommand::EditHistoryNarration {
            entry_id,
            narration: "세 번째 문장입니다.".to_string(),
        },
        &pack,
    )
    .expect("edit no-match");
    assert_eq!(latest_media(&edited_no_match.state), Some(vec![]));
}

#[test]
fn editing_an_earlier_turn_invalidates_its_cues_too() {
    let pack = sample_pack();
    let turn1 = set_media(&committed(&pack), &pack, vec![cue(0, "cafe-rain")])
        .expect("record on turn 1")
        .state;
    let (first_id, _) = ids(&turn1);
    let state = with_second_turn(&turn1, &pack);
    assert_eq!(
        state.game.history[0].media.as_deref().map(asset_ids),
        Some(vec!["cafe-rain"])
    );

    let edited = reduce(
        &state,
        EngineCommand::EditHistoryNarration {
            entry_id: first_id,
            narration: "지난 턴을 고쳤다.".to_string(),
        },
        &pack,
    )
    .expect("edit turn 1");
    assert_eq!(edited.state.game.history[0].media, Some(vec![]));
    assert_eq!(edited.state.game.history[1].media, None);
}

#[test]
fn cycle_turn_variant_invalidates_recorded_cues() {
    let pack = sample_pack();
    let state = with_second_turn(&committed(&pack), &pack);
    let undo_id = build_view(&state, &pack, None, None)
        .undo_checkpoint_id
        .expect("undo target");
    let restored = reduce(
        &state,
        EngineCommand::RestoreCheckpoint {
            checkpoint_id: undo_id,
        },
        &pack,
    )
    .expect("restore")
    .state;
    let recommitted = with_second_turn_narrated(&restored, &pack, SECOND_RETRY);
    assert!(
        recommitted.current_variants.is_some(),
        "undo seeded the variant list for turn 2"
    );

    let with_cues = set_media(&recommitted, &pack, vec![cue(0, "cafe-cup")]).expect("record");
    let (entry_id, _) = ids(&with_cues.state);
    let cycled = reduce(
        &with_cues.state,
        EngineCommand::CycleTurnVariant { delta: 1 },
        &pack,
    )
    .expect("cycle");
    assert_eq!(
        latest_media(&cycled.state),
        Some(vec![]),
        "the swapped-in variant has no cues of its own"
    );
    assert_eq!(cycled.state.game.history[1].id, entry_id);
    let back = reduce(
        &cycled.state,
        EngineCommand::CycleTurnVariant { delta: -1 },
        &pack,
    )
    .expect("cycle back");
    assert_eq!(
        latest_media(&back.state),
        Some(vec![]),
        "the pool stores prose only, so cycling back does not resurrect the cues"
    );
    let reselected = set_media(&back.state, &pack, vec![cue(0, "cafe-cup")]).expect("reselect");
    assert_eq!(
        latest_media(&reselected.state),
        Some(vec![cue(0, "cafe-cup")]),
        "the entry keeps its ids across a cycle"
    );
}

#[test]
fn continue_narration_preserves_cues_and_their_paragraph_indices() {
    let pack = sample_pack();
    let state = set_media(
        &committed(&pack),
        &pack,
        vec![cue(0, "cafe-rain"), cue(2, "tea-cold")],
    )
    .expect("record")
    .state;
    let before = state.game.history[0].media.clone();

    let requested = reduce(&state, EngineCommand::ContinueNarration, &pack).expect("continue");
    let gid = requested.state.pending.as_ref().unwrap().generation_id;
    let accepted = reduce(
        &requested.state,
        EngineCommand::AcceptGeneration {
            draft: Box::new(side_draft(gid, CONTINUATION)),
        },
        &pack,
    )
    .expect("accept continuation");

    let entry = &accepted.state.game.history[0];
    assert_eq!(
        entry.media, before,
        "a continuation never touches recorded cues"
    );
    assert!(entry.narration.ends_with(CONTINUATION));
    assert_eq!(
        blocks_of(entry),
        vec![
            (0, "비가 그쳤다.", Some("cafe-rain")),
            (1, "유나가 찻잔을 내려놓는다.", None),
            (2, "창밖은 아직 흐렸다.", Some("tea-cold")),
            (3, "유나가 창가로 걸어간다.", None),
            (4, "빗소리가 멀어진다.", None),
        ],
        "existing paragraphs keep their index, so their cues still fit"
    );
    assert_eq!(current_turn_snapshot(&accepted.state).media, before);
}

#[test]
fn group_scene_preserves_recorded_cues_like_a_continuation() {
    let pack = sample_pack();
    let state = set_media(&committed(&pack), &pack, vec![cue(1, "cafe-cup")])
        .expect("record")
        .state;
    let requested = reduce(&state, EngineCommand::GroupScene, &pack).expect("scene");
    let gid = requested.state.pending.as_ref().unwrap().generation_id;
    let accepted = reduce(
        &requested.state,
        EngineCommand::AcceptGeneration {
            draft: Box::new(side_draft(gid, "유나: \"비가 그쳤네.\"")),
        },
        &pack,
    )
    .expect("accept scene");
    assert_eq!(
        latest_media(&accepted.state),
        Some(vec![cue(1, "cafe-cup")])
    );
}

#[test]
fn automatic_choice_refresh_keeps_media_in_the_first_save_and_after_completion() {
    let pack = sample_pack();
    let (initial, gid) = start(&pack);
    let mut draft = valid_draft(gid, 1);
    draft.narration = OPENING.into();
    draft.choices.clear();
    let refresh = reduce(
        &initial,
        EngineCommand::AcceptGeneration {
            draft: Box::new(draft),
        },
        &pack,
    )
    .unwrap();
    let pending = refresh.state.pending.as_ref().unwrap();
    assert!(pending.choice_refresh);
    for cues in [vec![], vec![cue(0, "rain")]] {
        let assigned = set_media(&refresh.state, &pack, cues.clone()).unwrap();
        assert_eq!(
            assigned.state.snapshot_payload().history[0].media.as_ref(),
            Some(&cues)
        );
        assert!(
            assigned
                .effects
                .iter()
                .any(|e| matches!(e, EngineEffect::PublishView(v) if v.loading.is_some()))
        );
        let mut replacement = valid_draft(pending.generation_id, 0);
        replacement.choices = interesting_choices();
        for command in [
            EngineCommand::AcceptGeneration {
                draft: Box::new(replacement),
            },
            EngineCommand::CancelGeneration {
                generation_id: pending.generation_id,
            },
        ] {
            let finished = reduce(&assigned.state, command, &pack).unwrap();
            assert!(finished.state.pending.is_none());
            assert_eq!(latest_media(&finished.state).as_ref(), Some(&cues));
        }
    }
}

#[test]
fn choice_refresh_preserves_recorded_cues() {
    let pack = sample_pack();
    let state = set_media(&committed(&pack), &pack, vec![cue(0, "cafe-rain")])
        .expect("record")
        .state;
    let refreshed = reduce(&state, EngineCommand::RegenerateChoices, &pack).expect("refresh");
    let pending = refreshed.state.pending.as_ref().expect("refresh pending");
    assert!(pending.choice_refresh);
    let mut draft = valid_draft(pending.generation_id, 0);
    draft.choices = interesting_choices();
    let accepted = reduce(
        &refreshed.state,
        EngineCommand::AcceptGeneration {
            draft: Box::new(draft),
        },
        &pack,
    )
    .expect("accept refresh");
    assert!(accepted.state.pending.is_none(), "the refresh completed");
    assert_eq!(
        accepted.state.game.history[0].choices.len(),
        3,
        "the choices were replaced"
    );
    assert_eq!(
        latest_media(&accepted.state),
        Some(vec![cue(0, "cafe-rain")])
    );
}

// ---------------------------------------------------------------------------
// undo
// ---------------------------------------------------------------------------

#[test]
fn undo_restores_the_turn_with_the_cues_recorded_while_it_was_latest() {
    let pack = sample_pack();
    let turn1 = set_media(&committed(&pack), &pack, vec![cue(0, "cafe-rain")])
        .expect("record on turn 1")
        .state;
    let state = with_second_turn(&turn1, &pack);
    assert_eq!(
        state.game.history[0].media.as_deref().map(asset_ids),
        Some(vec!["cafe-rain"]),
        "cues recorded on turn 1 travel into turn 2's commit"
    );
    assert_eq!(
        state.game.history[1].media, None,
        "a new turn starts unselected"
    );

    let (id2, gen2) = ids(&state);
    let state = set_media(&state, &pack, vec![cue(0, "cafe-cup"), cue(1, "tea-cold")])
        .expect("record on turn 2")
        .state;
    let undo_id = build_view(&state, &pack, None, None)
        .undo_checkpoint_id
        .expect("undo target");

    let undone = reduce(
        &state,
        EngineCommand::RestoreCheckpoint {
            checkpoint_id: undo_id,
        },
        &pack,
    )
    .expect("undo");
    assert_eq!(undone.state.game.history.len(), 1);
    assert_eq!(
        latest_media(&undone.state),
        Some(vec![cue(0, "cafe-rain")]),
        "turn 1 carries the cues it had when turn 2 was committed on top of it"
    );

    let recommitted = with_second_turn(&undone.state, &pack);
    assert_eq!(
        latest_media(&recommitted),
        None,
        "a regenerated turn is a new entry: nothing is selected for it"
    );
    let stale = set_media_for(&recommitted, &pack, id2, gen2, vec![cue(0, "stale")])
        .expect("stale dispatch");
    assert_identity(&stale, &recommitted);
}

// ---------------------------------------------------------------------------
// save / load
// ---------------------------------------------------------------------------

fn strip_media(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(map) => {
            map.remove("media");
            for child in map.values_mut() {
                strip_media(child);
            }
        }
        serde_json::Value::Array(items) => {
            for child in items {
                strip_media(child);
            }
        }
        _ => {}
    }
}

fn canonical_bytes(value: &serde_json::Value) -> Vec<u8> {
    serde_json::to_vec(value).expect("canonical JSON")
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[test]
fn media_survives_save_and_load_through_the_payload() {
    let pack = sample_pack();
    let state = set_media(
        &committed(&pack),
        &pack,
        vec![cue(0, "cafe-rain"), cue(2, "tea-cold")],
    )
    .expect("record")
    .state;
    let cues = latest_media(&state).unwrap();

    let bytes = canonical_bytes(&serde_json::to_value(state.snapshot_payload()).unwrap());
    let back: SavePayload = serde_json::from_slice(&bytes).expect("deserialize payload");
    let restored = EngineState::from_snapshot_payload(&pack, back);
    assert_eq!(latest_media(&restored), Some(cues.clone()));
    assert_eq!(
        restored.game.history[0].generation_id,
        state.game.history[0].generation_id
    );
    assert_eq!(
        current_turn_snapshot(&restored).media,
        Some(cues.clone()),
        "the undo ring carries the cues"
    );

    // A recorded no-match is persisted as the distinction it is.
    let no_match = set_media(&committed(&pack), &pack, vec![])
        .expect("no-match")
        .state;
    let bytes = canonical_bytes(&serde_json::to_value(no_match.snapshot_payload()).unwrap());
    assert!(
        String::from_utf8_lossy(&bytes).contains(r#""media":[]"#),
        "the empty list is written, not skipped"
    );
    let back: SavePayload = serde_json::from_slice(&bytes).unwrap();
    let restored = EngineState::from_snapshot_payload(&pack, back);
    assert_eq!(latest_media(&restored), Some(vec![]));

    // The resumed state keeps accepting selections for the same entry.
    let (entry_id, generation_id) = ids(&restored);
    let resumed = set_media_for(
        &restored,
        &pack,
        entry_id,
        generation_id,
        vec![cue(1, "cafe-cup")],
    )
    .expect("resume");
    assert_eq!(
        latest_media(&resumed.state).as_deref().map(asset_ids),
        Some(vec!["cafe-cup"])
    );
}

#[test]
fn legacy_save_without_media_loads_unselected_and_projects_to_text() {
    let pack = sample_pack();

    // A save an older build wrote carries the same entries without the key.
    let state = set_media(&committed(&pack), &pack, vec![cue(0, "cafe-rain")])
        .expect("record")
        .state;
    let mut legacy = serde_json::to_value(state.snapshot_payload()).expect("payload value");
    strip_media(&mut legacy);
    let legacy_bytes = canonical_bytes(&legacy);
    let payload: SavePayload = serde_json::from_slice(&legacy_bytes).expect("legacy loads");
    assert_eq!(
        payload.stable_state.save_schema_version,
        story_model::SAVE_SCHEMA_VERSION
    );
    let restored = EngineState::from_snapshot_payload(&pack, payload);
    let entry = &restored.game.history[0];
    assert_eq!(
        entry.media, None,
        "legacy narration loads as text without cues"
    );
    assert_eq!(
        blocks_of(entry),
        vec![
            (0, "비가 그쳤다.", None),
            (1, "유나가 찻잔을 내려놓는다.", None),
            (2, "창밖은 아직 흐렸다.", None),
        ]
    );

    // A legacy turn takes a selection like any other, bounded by its own
    // paragraph count.
    let (entry_id, generation_id) = ids(&restored);
    let selected = set_media_for(
        &restored,
        &pack,
        entry_id,
        generation_id,
        vec![cue(2, "tea-cold")],
    )
    .expect("select on a legacy turn");
    assert_eq!(
        latest_media(&selected.state).as_deref().map(asset_ids),
        Some(vec!["tea-cold"])
    );
    let err = set_media_for(
        &selected.state,
        &pack,
        entry_id,
        generation_id,
        vec![cue(3, "past-the-end")],
    )
    .expect_err("the bound is the legacy narration's own paragraph count");
    assert_eq!(err.reason_code(), Some(ENGINE_INVALID_MEDIA_CUE));
}

#[test]
fn an_unselected_history_adds_no_bytes_so_old_payload_checksums_stay_valid() {
    let pack = sample_pack();
    let state = with_second_turn(&committed(&pack), &pack);
    assert!(state.game.history.iter().all(|entry| entry.media.is_none()));

    // Stripping `media` from an unselected payload changes nothing: the field
    // contributes no bytes, so the serialization (and with it the checksum) is
    // exactly what a build without the field wrote for the same state.
    let original = serde_json::to_value(state.snapshot_payload()).expect("payload value");
    let mut stripped = original.clone();
    strip_media(&mut stripped);
    let (original_bytes, stripped_bytes) = (canonical_bytes(&original), canonical_bytes(&stripped));
    assert_eq!(original_bytes, stripped_bytes);
    assert_eq!(sha256_hex(&original_bytes), sha256_hex(&stripped_bytes));
    assert!(!String::from_utf8_lossy(&original_bytes).contains("\"media\""));

    // The same holds per entry, which is the unit the checksum covers.
    let entry_json = serde_json::to_value(&state.game.history[1]).unwrap();
    assert!(entry_json.as_object().unwrap().get("media").is_none());
    let entry: HistoryEntry = serde_json::from_value(entry_json).unwrap();
    assert_eq!(entry.media, None);
}
