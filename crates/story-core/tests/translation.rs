//! Integration tests for the EN-first narration pipeline
//! ([`story_core::NarrationLanguage::EnTranslate`]): the model narrates in
//! English, the engine intercepts every draft before commit, and the Korean
//! translation lands through [`EngineCommand::AcceptTranslation`] /
//! degrades through [`EngineCommand::TranslationFailed`].
//!
//! The engine is driven exactly like the host drives generation: fish the
//! pending generation id out of the state, feed provider-shaped drafts back,
//! and observe the described side effects. The provider itself is not wired
//! here (story-core stays IO-free); the M1 `MockProvider::with_translation`
//! queue replays this same loop at the app layer.

use story_core::NarrationLanguage;
use story_core::engine::reduce;
use story_core::engine_cmd::{EngineCommand, EngineEffect};
use story_core::tests_support::{
    en_translate_engine_state, sample_pack, valid_draft, valid_draft_en,
};
use story_model::uuid::Uuid;

fn accept_generation(
    state: &story_core::engine::EngineState,
    pack: &story_model::StoryPack,
    draft: story_model::GeneratedTurnDraft,
) -> story_core::engine::Transition {
    reduce(
        state,
        EngineCommand::AcceptGeneration {
            draft: Box::new(draft),
        },
        pack,
    )
    .expect("AcceptGeneration is valid")
}

fn accept_translation(
    state: &story_core::engine::EngineState,
    pack: &story_model::StoryPack,
    generation_id: Uuid,
    text: &str,
) -> story_core::engine::Transition {
    reduce(
        state,
        EngineCommand::AcceptTranslation {
            generation_id,
            text: text.to_string(),
        },
        pack,
    )
    .expect("AcceptTranslation is valid")
}

fn translation_failed(
    state: &story_core::engine::EngineState,
    pack: &story_model::StoryPack,
    generation_id: Uuid,
    reason: &str,
) -> story_core::engine::Transition {
    reduce(
        state,
        EngineCommand::TranslationFailed {
            generation_id,
            reason: reason.to_string(),
        },
        pack,
    )
    .expect("TranslationFailed is valid")
}

/// `StartNewGame` on an EnTranslate state; returns the state plus the opening
/// generation id.
fn start_en() -> (
    story_core::engine::EngineState,
    story_model::StoryPack,
    Uuid,
) {
    let pack = sample_pack();
    let mut state = en_translate_engine_state(&pack);
    let transition = reduce(&state, EngineCommand::StartNewGame, &pack).expect("starts");
    state = transition.state;
    let gid = state
        .pending
        .as_ref()
        .expect("opening pending")
        .generation_id;
    // The opening request itself must carry the EN narration contract.
    let opening_request = transition
        .effects
        .iter()
        .find_map(|effect| match effect {
            EngineEffect::RequestGeneration { request, .. } => Some(request.clone()),
            _ => None,
        })
        .expect("StartNewGame emits RequestGeneration");
    assert!(
        opening_request.messages[0]
            .content
            .contains("natural English prose"),
        "the EnTranslate turn prompt must instruct English narration"
    );
    (state, pack, gid)
}

/// Drive the opening turn through the full EN-first loop and return the
/// committed state (turn 1 on history).
fn commit_opening_turn(
    narration_en: &str,
    narration_ko: &str,
) -> (
    story_core::engine::EngineState,
    story_model::StoryPack,
    story_model::HistoryEntry,
) {
    let (state, pack, gid) = start_en();
    let t = accept_generation(&state, &pack, valid_draft_en(gid, 2, narration_en));
    let t = accept_translation(&t.state, &pack, gid, narration_ko);
    let entry = t.state.game.history.last().cloned().expect("committed");
    (t.state, pack, entry)
}

#[test]
fn en_translate_happy_path_intercepts_then_commits_translated_narration() {
    let narration_en = "Yuna nods slowly, watching the rain trace the classroom window.";
    let narration_ko = "유나가 천천히 고개를 끄덕이며 교실 창문을 따라 흐르는 빗줄기를 바라본다.";
    let (state, pack, gid) = start_en();

    // The English draft is held, not committed.
    let held = accept_generation(&state, &pack, valid_draft_en(gid, 2, narration_en));
    assert!(
        held.state.game.history.is_empty(),
        "no untranslated narration may commit"
    );
    let pending = held.state.pending.as_ref().expect("pending kept");
    assert_eq!(pending.generation_id, gid);
    assert!(
        pending.awaiting_translation.is_some(),
        "the draft must be stashed for translation"
    );
    assert!(
        !held
            .effects
            .iter()
            .any(|effect| matches!(effect, EngineEffect::RequestGeneration { .. })),
        "the interception emits no further generation request"
    );

    // The engine hands the host an authored translation request.
    let (request_gid, request) = held
        .state
        .pending
        .as_ref()
        .and_then(|p| {
            p.awaiting_translation
                .as_ref()
                .map(|awaiting| (p.generation_id, &awaiting.request))
        })
        .expect("translation work exposed");
    assert_eq!(request_gid, gid);
    assert!(
        request.messages[0].content.contains("전문 문학 번역가"),
        "fixed Korean translation system prompt: {}",
        request.messages[0].content
    );
    assert!(
        request.messages[1].content.contains(narration_en),
        "the English source rides the user message"
    );

    // M3: the interception ALSO describes the translation work as an effect —
    // the host's trigger for the translation pass — under the same generation
    // id, with the same engine-authored request the state mirror exposes.
    let effect_request = held
        .effects
        .iter()
        .find_map(|effect| match effect {
            EngineEffect::RequestTranslation {
                generation_id,
                request,
            } => Some((*generation_id, request.clone())),
            _ => None,
        })
        .expect("the interception emits RequestTranslation");
    assert_eq!(effect_request.0, gid);
    assert_eq!(
        effect_request.1.messages[0].content, request.messages[0].content,
        "the effect carries the same authored prompt as the state mirror"
    );

    // The Korean translation commits, paired with its English source.
    let committed = accept_translation(&held.state, &pack, gid, narration_ko);
    assert!(committed.state.pending.is_none(), "pending cleared");
    let entry = committed.state.game.history.last().expect("committed turn");
    assert_eq!(entry.narration, narration_ko);
    assert_eq!(entry.narration_source_en.as_deref(), Some(narration_en));
    assert_eq!(entry.turn, 1);
}

#[test]
fn en_translate_gate_runs_on_the_korean_translation() {
    let ko_turn1 = "유나가 천천히 고개를 끄덕이며 교실 창문을 따라 흐르는 빗줄기를 바라본다.";
    let (state, pack, _entry) = commit_opening_turn(
        "Yuna nods slowly, watching the rain trace the classroom window.",
        ko_turn1,
    );

    // Next turn: a translation that duplicates turn 1's narration verbatim
    // must be caught by the narration gate — as a repair request, never a
    // commit.
    let submitted = reduce(
        &state,
        EngineCommand::SubmitChoice {
            choice_id: "choice-0".to_string(),
        },
        &pack,
    )
    .expect("submit");
    submitted.state.pending.as_ref().expect("pending");
    let gid2 = submitted.state.pending.as_ref().unwrap().generation_id;

    let held = accept_generation(
        &submitted.state,
        &pack,
        valid_draft_en(
            gid2,
            1,
            "She turns toward the rain and asks a quiet question.",
        ),
    );
    let gated = accept_translation(&held.state, &pack, gid2, ko_turn1);
    assert!(
        gated.state.game.history.len() == 1,
        "the duplicated translation must not commit"
    );
    assert!(
        gated
            .effects
            .iter()
            .any(|effect| matches!(effect, EngineEffect::RequestGeneration { .. })),
        "the gate must fire a narration repair request"
    );
    let pending = gated.state.pending.as_ref().expect("repair pending");
    assert!(
        pending.awaiting_translation.is_none(),
        "no translation waits while the repair runs"
    );
    assert!(pending.narration_repair.is_some(), "repair bookkeeping set");

    // The repair instruction asks for an ENGLISH rewrite (the fresh repair
    // draft re-enters the translation pipeline).
    let repair_request = gated
        .effects
        .iter()
        .find_map(|effect| match effect {
            EngineEffect::RequestGeneration { request, .. } => Some(request.clone()),
            _ => None,
        })
        .expect("repair RequestGeneration");
    let repair_user = repair_request
        .messages
        .iter()
        .rev()
        .find(|message| message.role == "user")
        .expect("repair user message");
    assert!(
        repair_user.content.contains("natural English"),
        "the repair must rewrite in English: {}",
        repair_user.content
    );
    assert!(
        repair_user
            .content
            .contains("narration 필드는 영어로 다시 쓴다"),
        "the repair instructions must name the English field rule"
    );

    // The repaired English draft is intercepted again, then the distinct
    // Korean translation commits.
    let repair_gid = gated.state.pending.as_ref().unwrap().generation_id;
    let held2 = accept_generation(
        &gated.state,
        &pack,
        valid_draft_en(
            repair_gid,
            1,
            "The kettle clicks off; she slides a second cup across the table.",
        ),
    );
    assert!(
        held2
            .state
            .pending
            .as_ref()
            .unwrap()
            .awaiting_translation
            .is_some()
    );
    let ko_turn2 = "주전자가 소리를 내며 꺼지고, 유나가 두 번째 잔을 테이블 너머로 밀어 놓는다.";
    let committed = accept_translation(&held2.state, &pack, repair_gid, ko_turn2);
    assert_eq!(
        committed.state.game.history.len(),
        2,
        "the repaired, re-translated turn commits"
    );
    let entry = committed.state.game.history.last().unwrap();
    assert_eq!(entry.narration, ko_turn2);
    assert_eq!(
        entry.narration_source_en.as_deref(),
        Some("The kettle clicks off; she slides a second cup across the table.")
    );
    assert!(committed.state.pending.is_none());
}

#[test]
fn translation_failed_commits_english_narration_with_audit_entry() {
    let narration_en = "Yuna studies the letter for a long moment before answering.";
    let (state, pack, gid) = start_en();
    let held = accept_generation(&state, &pack, valid_draft_en(gid, 2, narration_en));

    let degraded = translation_failed(&held.state, &pack, gid, "provider timeout");
    assert!(degraded.state.pending.is_none(), "no hang: stash cleared");
    let entry = degraded.state.game.history.last().expect("degraded commit");
    assert_eq!(
        entry.narration, narration_en,
        "the English narration commits as-is on degradation"
    );
    assert!(
        entry.narration_source_en.is_none(),
        "no translation exists to pair"
    );
    assert!(
        degraded.state.quality_pressure == 0,
        "a translation outage must not bump generation quality pressure"
    );
    let audit_entry = degraded
        .state
        .audit_tail
        .iter()
        .find(|entry| entry.field_path == "narration.translation")
        .expect("degradation recorded in the audit tail");
    assert_eq!(audit_entry.generation_id, gid);
    assert_eq!(audit_entry.turn, entry.turn);
    assert!(
        audit_entry
            .proposed
            .as_str()
            .is_some_and(|text| text == "translation_degraded: provider timeout"),
        "audit text: {:?}",
        audit_entry.proposed
    );
}

#[test]
fn unknown_or_stale_translation_callbacks_are_discarded() {
    let (state, pack, gid) = start_en();
    let held = accept_generation(
        &state,
        &pack,
        valid_draft_en(gid, 2, "The classroom falls quiet around the letter."),
    );

    // Unknown generation id: both callbacks are identity transitions.
    let stray = Uuid::new_v4();
    for transition in [
        accept_translation(&held.state, &pack, stray, "무시된 번역"),
        translation_failed(&held.state, &pack, stray, "무시된 실패"),
    ] {
        assert!(transition.effects.is_empty(), "identity emits no effects");
        assert!(
            transition
                .state
                .pending
                .as_ref()
                .is_some_and(|pending| pending.awaiting_translation.is_some()),
            "the stash must survive a stray callback"
        );
        assert_eq!(
            transition.state.game.history.len(),
            held.state.game.history.len()
        );
    }

    // Matching id but nothing stashed (the draft has not been intercepted
    // yet): also identity.
    let early = accept_translation(&state, &pack, gid, "이른 번역");
    assert!(early.effects.is_empty());
    assert!(
        early
            .state
            .pending
            .as_ref()
            .is_none_or(|pending| pending.awaiting_translation.is_none()),
        "no stash may appear for an untranslated pending"
    );
}

#[test]
fn cancel_during_awaiting_translation_restores_the_checkpoint() {
    let (state, pack, gid) = start_en();
    let held = accept_generation(
        &state,
        &pack,
        valid_draft_en(gid, 2, "She waits by the door, umbrella still dripping."),
    );
    let checkpoint = held
        .state
        .pending
        .as_ref()
        .expect("pending")
        .checkpoint
        .clone();

    let cancelled = reduce(
        &held.state,
        EngineCommand::CancelGeneration { generation_id: gid },
        &pack,
    )
    .expect("cancel");
    assert!(
        cancelled.state.pending.is_none(),
        "pending dropped wholesale"
    );
    assert_eq!(
        serde_json::to_string(&cancelled.state.game).unwrap(),
        serde_json::to_string(&checkpoint).unwrap(),
        "the committed state is restored byte-identically"
    );
    assert!(
        cancelled
            .state
            .pending
            .as_ref()
            .and_then(|p| p.awaiting_translation.as_ref())
            .is_none(),
        "no translation work leaks past the cancel"
    );
    assert!(cancelled.state.lineage.is_empty());
}

#[test]
fn side_continue_translates_and_appends_the_english_source() {
    let (state, pack, _entry) = commit_opening_turn(
        "Yuna nods slowly, watching the rain trace the classroom window.",
        "유나가 천천히 고개를 끄덕이며 교실 창문을 따라 흐르는 빗줄기를 바라본다.",
    );

    let requested = reduce(&state, EngineCommand::ContinueNarration, &pack).expect("continue");
    let gid = requested
        .state
        .pending
        .as_ref()
        .expect("side pending")
        .generation_id;

    // The side prompt carries the EN narration contract for continuations.
    let side_request = requested
        .effects
        .iter()
        .find_map(|effect| match effect {
            EngineEffect::RequestGeneration { request, .. } => Some(request.clone()),
            _ => None,
        })
        .expect("side RequestGeneration");
    assert!(
        side_request.messages[0]
            .content
            .contains("natural English prose")
    );

    let held = accept_generation(
        &requested.state,
        &pack,
        valid_draft_en(
            gid,
            0,
            "Outside, a bus hisses past through the standing water.",
        ),
    );
    assert!(
        held.state.game.history.len() == 1,
        "the untranslated side bit must not append"
    );
    assert!(
        held.state
            .pending
            .as_ref()
            .unwrap()
            .awaiting_translation
            .is_some()
    );

    let appended = accept_translation(
        &held.state,
        &pack,
        gid,
        "바깥에서는 버스가 고인 물을 가르며 지나갔다.",
    );
    assert!(appended.state.pending.is_none());
    let entry = appended.state.game.history.last().unwrap();
    assert_eq!(entry.turn, 1, "a continuation opens no new turn");
    assert_eq!(
        entry.narration,
        "유나가 천천히 고개를 끄덕이며 교실 창문을 따라 흐르는 빗줄기를 바라본다.\n\n\
         바깥에서는 버스가 고인 물을 가르며 지나갔다."
    );
    assert_eq!(
        entry.narration_source_en.as_deref(),
        Some(
            "Yuna nods slowly, watching the rain trace the classroom window.\n\n\
             Outside, a bus hisses past through the standing water."
        ),
        "the English side bit appends to the tracked source"
    );
}

#[test]
fn side_continue_on_korean_native_entry_does_not_gain_english_source() {
    let pack = sample_pack();
    let mut state = en_translate_engine_state(&pack);
    // Commit an opening turn natively (Ko pipeline semantics via a draft that
    // already carries its source), then strip the source to model a
    // Korean-native entry.
    let opening = reduce(&state, EngineCommand::StartNewGame, &pack).expect("starts");
    state = opening.state;
    let gid = state.pending.as_ref().unwrap().generation_id;
    let mut native = valid_draft(gid, 2);
    native.narration_source_en = Some("already paired".to_string());
    let committed = accept_generation(&state, &pack, native);
    state = committed.state;
    // Force the entry Korean-native: no English source tracked.
    state.game.history.last_mut().unwrap().narration_source_en = None;

    let requested = reduce(&state, EngineCommand::ContinueNarration, &pack).expect("continue");
    let side_gid = requested.state.pending.as_ref().unwrap().generation_id;
    let held = accept_generation(
        &requested.state,
        &pack,
        valid_draft_en(side_gid, 0, "The lights flicker once."),
    );
    let appended = accept_translation(&held.state, &pack, side_gid, "조명이 한 번 깜빡였다.");
    let entry = appended.state.game.history.last().unwrap();
    assert!(
        entry.narration.contains("조명이 한 번 깜빡였다."),
        "the Korean translation appends"
    );
    assert!(
        entry.narration_source_en.is_none(),
        "a Korean-native entry never gains a spurious English source"
    );
}

#[test]
fn ko_sessions_neither_stash_nor_expose_translation_work() {
    let pack = sample_pack();
    let state = story_core::engine::EngineState::initial(&pack);
    assert_eq!(state.narration_language, NarrationLanguage::Ko);
    let started = reduce(&state, EngineCommand::StartNewGame, &pack).expect("starts");
    let gid = started.state.pending.as_ref().unwrap().generation_id;

    // A plain Korean draft commits directly — no interception.
    let committed = accept_generation(&started.state, &pack, valid_draft(gid, 2));
    assert_eq!(committed.state.game.history.len(), 1);
    assert!(committed.state.pending.is_none());
    assert!(
        committed.state.game.history[0]
            .narration_source_en
            .is_none(),
        "the native pipeline pairs no English source"
    );
    assert!(
        committed
            .state
            .pending
            .as_ref()
            .and_then(|p| p.awaiting_translation.as_ref())
            .is_none()
    );
}

#[test]
fn late_translation_callbacks_after_cancel_are_discarded() {
    let (state, pack, gid) = start_en();
    let held = accept_generation(
        &state,
        &pack,
        valid_draft_en(gid, 2, "She waits by the door, umbrella still dripping."),
    );
    let checkpoint = held
        .state
        .pending
        .as_ref()
        .expect("pending")
        .checkpoint
        .clone();

    let cancelled = reduce(
        &held.state,
        EngineCommand::CancelGeneration { generation_id: gid },
        &pack,
    )
    .expect("cancel");
    assert!(cancelled.state.pending.is_none());

    for late in [
        accept_translation(&cancelled.state, &pack, gid, "취소 후 뒤늦은 번역"),
        translation_failed(&cancelled.state, &pack, gid, "late failure"),
    ] {
        assert!(late.effects.is_empty(), "late callback must be identity");
        assert!(late.audit.is_empty(), "late callback must not audit");
        assert!(late.state.pending.is_none(), "pending stays cleared");
        assert!(
            late.state.audit_tail.is_empty(),
            "no degradation audit recorded for cancelled turn"
        );
        assert_eq!(
            serde_json::to_string(&late.state.game).unwrap(),
            serde_json::to_string(&checkpoint).unwrap(),
            "checkpoint remains byte-identically intact"
        );
    }
}

#[test]
fn choice_refresh_and_suggest_action_are_exempt_from_translation() {
    let (state, pack, _entry) = commit_opening_turn(
        "Yuna nods slowly, watching the rain trace the classroom window.",
        "유나가 천천히 고개를 끄덕이며 교실 창문을 따라 흐르는 빗줄기를 바라본다.",
    );

    // 1. choice_refresh draft commits directly without RequestTranslation or stash.
    let refreshing = reduce(&state, EngineCommand::RegenerateChoices, &pack).expect("refresh");
    let refresh_gid = refreshing
        .state
        .pending
        .as_ref()
        .expect("refresh pending")
        .generation_id;
    assert!(refreshing.state.pending.as_ref().unwrap().choice_refresh);

    let mut refresh_draft = valid_draft_en(refresh_gid, 0, "Unused English refresh narration.");
    refresh_draft.choices = vec![
        story_model::Choice {
            id: "r-0".to_string(),
            label: "지금 떠났던 이유를 솔직하게 묻는다".to_string(),
            intent: "거절 가능성을 감수하고 관계의 핵심 질문에 답을 요구한다".to_string(),
            tone: None,
            target: None,
            risk: story_model::RiskLevel::High,
            hidden_requirements: vec![],
            preview: Some("회피하던 이별의 이유와 두 사람의 거리를 시험한다".to_string()),
        },
        story_model::Choice {
            id: "r-1".to_string(),
            label: "찢긴 승차권의 날짜를 함께 확인한다".to_string(),
            intent: "말과 맞지 않는 구체적인 시간 단서를 확인한다".to_string(),
            tone: None,
            target: None,
            risk: story_model::RiskLevel::Low,
            hidden_requirements: vec![],
            preview: Some("과거의 설명에서 어긋난 날짜 하나를 확인한다".to_string()),
        },
        story_model::Choice {
            id: "r-2".to_string(),
            label: "막차 전에 강변 전시로 함께 이동하자고 제안한다".to_string(),
            intent: "남은 시간을 걸고 장소와 대화 조건을 바꾼다".to_string(),
            tone: None,
            target: None,
            risk: story_model::RiskLevel::Medium,
            hidden_requirements: vec![],
            preview: Some(
                "제안을 받아들이는지에 따라 다음 장소와 대화 시간이 달라진다".to_string(),
            ),
        },
    ];
    let refreshed = accept_generation(&refreshing.state, &pack, refresh_draft);
    assert!(
        !refreshed
            .effects
            .iter()
            .any(|effect| matches!(effect, EngineEffect::RequestTranslation { .. })),
        "choice_refresh must not emit RequestTranslation"
    );
    assert!(
        refreshed.state.pending.is_none(),
        "choice_refresh settles without stashing for translation"
    );
    assert_eq!(
        refreshed.state.game.history.last().unwrap().choices[0].id,
        "r-0"
    );

    // 2. SuggestAction side draft is also exempt from translation.
    let suggest_req =
        reduce(&refreshed.state, EngineCommand::SuggestAction, &pack).expect("suggest");
    let suggest_gid = suggest_req
        .state
        .pending
        .as_ref()
        .expect("suggest pending")
        .generation_id;
    let suggested = accept_generation(
        &suggest_req.state,
        &pack,
        valid_draft_en(suggest_gid, 0, "유나에게 편지를 건네자고 제안한다."),
    );
    assert!(
        !suggested
            .effects
            .iter()
            .any(|effect| matches!(effect, EngineEffect::RequestTranslation { .. })),
        "SuggestAction must not emit RequestTranslation"
    );
    assert!(
        suggested.state.pending.is_none(),
        "SuggestAction settles directly without stashing"
    );
    let mut final_state = suggested.state;
    assert_eq!(
        final_state.take_suggested_action().as_deref(),
        Some("유나에게 편지를 건네자고 제안한다.")
    );
}

#[test]
fn degraded_en_draft_tripping_stalled_progress_issues_repair_without_degraded_audit() {
    // Commit turn 1 with zero patch progress so turn 2's zero-progress draft
    // triggers StalledProgress in assess_narration.
    let (state, pack, gid1) = start_en();
    let held1 = accept_generation(
        &state,
        &pack,
        valid_draft_en(gid1, 0, "Yuna sits quietly by the classroom window."),
    );
    let state = accept_translation(
        &held1.state,
        &pack,
        gid1,
        "유나가 교실 창가에 조용히 앉아 있다.",
    )
    .state;
    let submitted = reduce(
        &state,
        EngineCommand::SubmitChoice {
            choice_id: "choice-0".to_string(),
        },
        &pack,
    )
    .expect("submit");
    let gid2 = submitted.state.pending.as_ref().unwrap().generation_id;

    // Distinct English prose with no patch/summary progress → stashed first.
    let held = accept_generation(
        &submitted.state,
        &pack,
        valid_draft_en(gid2, 0, "Raindrops patter steadily on the dark glass."),
    );
    assert!(
        held.state
            .pending
            .as_ref()
            .unwrap()
            .awaiting_translation
            .is_some()
    );

    // Translation fails → degraded EN draft enters quality gate → trips StalledProgress → repair!
    let repaired = translation_failed(&held.state, &pack, gid2, "translator timeout");
    assert_eq!(
        repaired.state.game.history.len(),
        1,
        "stalled degraded draft must not commit"
    );
    assert!(
        repaired
            .effects
            .iter()
            .any(|effect| matches!(effect, EngineEffect::RequestGeneration { .. })),
        "StalledProgress must issue a repair RequestGeneration"
    );
    let pending = repaired.state.pending.as_ref().expect("repair pending");
    assert!(pending.narration_repair.is_some(), "narration repair armed");
    assert!(
        pending.awaiting_translation.is_none(),
        "translation stash cleared while repair runs"
    );
    assert!(
        !repaired
            .audit
            .iter()
            .any(|entry| entry.reason_code.as_deref() == Some("translation_degraded")),
        "uncommitted repair must not emit a translation_degraded audit entry"
    );
    assert!(
        !repaired
            .state
            .audit_tail
            .iter()
            .any(|entry| entry.reason_code.as_deref() == Some("translation_degraded")),
        "audit_tail must not record translation_degraded for an uncommitted repair"
    );
}

#[test]
fn duplicate_accept_generation_while_stashed_is_identity() {
    let (state, pack, gid) = start_en();
    let held = accept_generation(
        &state,
        &pack,
        valid_draft_en(gid, 2, "Yuna glances up from the open notebook."),
    );
    let first_req_content = held
        .state
        .pending
        .as_ref()
        .and_then(|p| p.awaiting_translation.as_ref())
        .expect("stashed")
        .request
        .messages[1]
        .content
        .clone();

    // Redelivering AcceptGeneration while awaiting_translation is set must be an
    // identity transition: no second RequestTranslation, original stash kept.
    let duplicate = accept_generation(
        &held.state,
        &pack,
        valid_draft_en(gid, 2, "A completely different second draft."),
    );
    assert!(
        duplicate.effects.is_empty(),
        "duplicate must emit no effects"
    );
    assert!(duplicate.audit.is_empty(), "duplicate must emit no audit");
    assert_eq!(
        duplicate
            .state
            .pending
            .as_ref()
            .and_then(|p| p.awaiting_translation.as_ref())
            .expect("original stash preserved")
            .request
            .messages[1]
            .content,
        first_req_content
    );
}

// ---------------------------------------------------------------------------
// Review follow-ups: empty-translation degradation and stale-source clearing.
// ---------------------------------------------------------------------------

#[test]
fn empty_accept_translation_degrades_instead_of_entering_repair() {
    let (state, pack, gid) = start_en();
    let held = accept_generation(&state, &pack, valid_draft_en(gid, 2, "Rain stopped."));

    let degraded = accept_translation(&held.state, &pack, gid, "   ");
    assert!(degraded.state.pending.is_none(), "no hang: stash cleared");
    let entry = degraded.state.game.history.last().expect("degraded commit");
    assert_eq!(
        entry.narration, "Rain stopped.",
        "an empty translation degrades to the English source, not an Empty repair loop"
    );
    assert!(entry.narration_source_en.is_none());
    assert!(
        !degraded
            .effects
            .iter()
            .any(|effect| matches!(effect, EngineEffect::RequestGeneration { .. })),
        "empty translation must not re-generate the English turn"
    );
    assert!(
        degraded
            .state
            .audit_tail
            .iter()
            .any(|entry| entry.field_path == "narration.translation"),
        "degradation is audited"
    );
}

#[test]
fn editing_history_clears_the_stale_english_source() {
    let (state, pack, entry) = commit_opening_turn("Rain stopped.", "비가 그쳤다.");
    assert_eq!(entry.narration_source_en.as_deref(), Some("Rain stopped."));

    let edited = reduce(
        &state,
        EngineCommand::EditHistoryNarration {
            entry_id: entry.id,
            narration: "새로 쓴 내레이션입니다.".to_string(),
        },
        &pack,
    )
    .expect("edit");
    let last = edited.state.game.history.last().expect("entry");
    assert_eq!(last.narration, "새로 쓴 내레이션입니다.");
    assert!(
        last.narration_source_en.is_none(),
        "an edited turn must not keep feeding its pre-edit English source to prompts"
    );
}

#[test]
fn cycling_variant_clears_the_stale_english_source() {
    // Turn 1 + turn 2 through the full EN-first loop, then undo turn 2 and
    // recommit it with different prose so the variant pool has two entries.
    let (state, pack, gid) = start_en();
    let t1 = accept_generation(&state, &pack, valid_draft_en(gid, 2, "Rain one."));
    let t1 = accept_translation(&t1.state, &pack, gid, "비가 그쳤다.");
    let submitted = reduce(
        &t1.state,
        EngineCommand::SubmitChoice {
            choice_id: "choice-0".to_string(),
        },
        &pack,
    )
    .expect("submit");
    let gid2 = submitted
        .state
        .pending
        .as_ref()
        .expect("pending")
        .generation_id;
    let t2 = accept_generation(
        &submitted.state,
        &pack,
        valid_draft_en(gid2, -1, "Rain two."),
    );
    let t2 = accept_translation(&t2.state, &pack, gid2, "빗방울이 굴러갔다.");
    let undo_id = story_core::engine::build_view(&t2.state, &pack, None, None)
        .undo_checkpoint_id
        .expect("undo target after two turns");
    let restored = reduce(
        &t2.state,
        EngineCommand::RestoreCheckpoint {
            checkpoint_id: undo_id,
        },
        &pack,
    )
    .expect("undo turn 2");

    let resubmitted = reduce(
        &restored.state,
        EngineCommand::SubmitChoice {
            choice_id: "choice-0".to_string(),
        },
        &pack,
    )
    .expect("resubmit");
    let gid3 = resubmitted
        .state
        .pending
        .as_ref()
        .expect("pending")
        .generation_id;
    let t2b = accept_generation(
        &resubmitted.state,
        &pack,
        valid_draft_en(gid3, -1, "Rain anew."),
    );
    let t2b = accept_translation(&t2b.state, &pack, gid3, "빗줄기가 새로 시작됐다.");
    let entry = t2b.state.game.history.last().expect("recommitted");
    assert_eq!(
        entry.narration_source_en.as_deref(),
        Some("Rain anew."),
        "the recommit pairs its own English source"
    );

    let cycled = reduce(
        &t2b.state,
        EngineCommand::CycleTurnVariant { delta: 1 },
        &pack,
    )
    .expect("cycle");
    let last = cycled.state.game.history.last().expect("entry");
    assert_eq!(
        last.narration, "빗방울이 굴러갔다.",
        "cycling rotates to the discarded variant prose"
    );
    assert!(
        last.narration_source_en.is_none(),
        "a cycled variant must not keep the other attempt's English source"
    );
}
