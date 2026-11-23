//! SillyTavern chat-log parsing: a chat export (JSONL, or a JSON object with
//! a `chat` array) becomes ordered character turns with the player action
//! that preceded each one.
//!
//! Mapping contract: a character message is one story turn; user messages
//! attach to the NEXT character turn as its player action (multiple user
//! messages join with newlines). Swipes are already resolved by ST into `mes`.

use crate::report::ImportReport;

/// One character turn with the player action that preceded it.
#[derive(Clone, Debug)]
pub struct ImportedChatTurn {
    /// The character's message (one history entry's narration).
    pub narration: String,
    /// The user message(s) immediately before it, joined with newlines.
    pub player_action: Option<String>,
}

/// Parse a chat export. Report notes record skipped metadata lines and any
/// trailing user message that has no character reply.
pub fn parse_chat(text: &str, report: &mut ImportReport) -> Result<Vec<ImportedChatTurn>, String> {
    if let Some(turns) = parse_risu_chat(text, report)? {
        return Ok(turns);
    }
    let messages = parse_messages(text)?;
    let mut pending_action: Option<String> = None;
    let mut turns = Vec::new();
    let mut skipped = 0_usize;
    for message in &messages {
        let Some(mes) = message.get("mes").and_then(serde_json::Value::as_str) else {
            // The first line of an ST export is chat metadata, not a message.
            skipped += 1;
            continue;
        };
        let mes = mes.trim();
        if mes.is_empty() {
            skipped += 1;
            continue;
        }
        let is_user = message
            .get("is_user")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        if is_user {
            match pending_action.as_mut() {
                Some(existing) => {
                    existing.push('\n');
                    existing.push_str(mes);
                }
                None => pending_action = Some(mes.to_string()),
            }
            continue;
        }
        turns.push(ImportedChatTurn {
            narration: mes.to_string(),
            player_action: pending_action.take(),
        });
    }
    if pending_action.is_some() {
        report.note_approximation("마지막 플레이어 메시지는 응답이 없어 생략했습니다");
    }
    if skipped > 0 {
        report.note_approximation(&format!(
            "메시지가 아닌 줄 {skipped}개 생략 (채팅 메타데이터 등)"
        ));
    }
    if turns.is_empty() {
        return Err("채팅 파일에서 캐릭터 메시지를 찾지 못했습니다".to_string());
    }
    Ok(turns)
}

/// Parse a RisuAI chat export (`exportChat`: `{"type":"risuChat","ver":2,
/// "data":{"message":[{"role":"user"|"char","data":"…"}]}}`).
/// `risuAllChats` carries an array of chats — the longest one is seeded,
/// the rest are noted. Returns `Ok(None)` when the text is not Risu-shaped,
/// so the SillyTavern path stays authoritative for ST files.
fn parse_risu_chat(
    text: &str,
    report: &mut ImportReport,
) -> Result<Option<Vec<ImportedChatTurn>>, String> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text.trim()) else {
        return Ok(None);
    };
    let chat_type = value.get("type").and_then(serde_json::Value::as_str);
    if !matches!(chat_type, Some("risuChat") | Some("risuAllChats")) {
        return Ok(None);
    }
    let version = value.get("ver").and_then(serde_json::Value::as_i64);
    if version != Some(2) {
        return Err(format!(
            "지원하지 않는 RisuAI 채팅 버전입니다 ({:?}) — ver 2만 지원합니다",
            version.unwrap_or(0)
        ));
    }
    let chats: Vec<serde_json::Value> = match chat_type {
        Some("risuChat") => vec![
            value
                .get("data")
                .cloned()
                .ok_or("risuChat에 data가 없습니다")?,
        ],
        _ => serde_json::from_value(
            value
                .get("data")
                .cloned()
                .ok_or("risuAllChats에 data가 없습니다")?,
        )
        .map_err(|e| format!("risuAllChats의 대화 목록을 해석하지 못했습니다: {e}"))?,
    };
    let picked = chats
        .iter()
        .max_by_key(|chat| {
            chat.get("message")
                .and_then(serde_json::Value::as_array)
                .map(Vec::len)
                .unwrap_or(0)
        })
        .ok_or("risuAllChats에 대화가 없습니다")?;
    if chats.len() > 1 {
        report.note_approximation(&format!(
            "RisuAI 대화 {}개 중 메시지가 가장 많은 대화를 시드로 사용했습니다",
            chats.len()
        ));
    }
    let messages = picked
        .get("message")
        .and_then(serde_json::Value::as_array)
        .ok_or("RisuAI 채팅에 message 배열이 없습니다")?;
    let mut turns = Vec::new();
    let mut pending_action: Option<String> = None;
    let mut skipped = 0_usize;
    for message in messages {
        let text = message.get("data").and_then(serde_json::Value::as_str);
        let Some(text) = text.map(str::trim).filter(|t| !t.is_empty()) else {
            skipped += 1;
            continue;
        };
        // Comments and disabled messages never reached the prompt in Risu;
        // seeding them would rewrite history the user never played.
        if message
            .get("isComment")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
            || !matches!(
                message.get("disabled"),
                None | Some(serde_json::Value::Bool(false))
            )
        {
            skipped += 1;
            continue;
        }
        match message.get("role").and_then(serde_json::Value::as_str) {
            Some("user") => match pending_action.as_mut() {
                Some(existing) => {
                    existing.push('\n');
                    existing.push_str(text);
                }
                None => pending_action = Some(text.to_string()),
            },
            Some("char") => turns.push(ImportedChatTurn {
                narration: text.to_string(),
                player_action: pending_action.take(),
            }),
            _ => skipped += 1,
        }
    }
    if pending_action.is_some() {
        report.note_approximation("마지막 플레이어 메시지는 응답이 없어 생략했습니다");
    }
    if skipped > 0 {
        report.note_approximation(&format!(
            "메시지가 아닌 항목 {skipped}개 생략 (주석·비활성 메시지 등)"
        ));
    }
    if turns.is_empty() {
        return Err("RisuAI 채팅 파일에서 캐릭터 메시지를 찾지 못했습니다".to_string());
    }
    Ok(Some(turns))
}

/// Accept both shapes: a JSON object with a `chat` array, or JSONL lines.
fn parse_messages(text: &str) -> Result<Vec<serde_json::Value>, String> {
    let trimmed = text.trim();
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) {
        if let Some(chat) = value.get("chat") {
            return serde_json::from_value(chat.clone())
                .map_err(|e| format!("chat 배열을 해석하지 못했습니다: {e}"));
        }
        if value.get("mes").is_some() {
            return Ok(vec![value]);
        }
        return Err("이 파일은 채팅 내보내기가 아닙니다 (mes/chat 없음)".to_string());
    }
    let mut out = Vec::new();
    for (index, line) in trimmed.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        match serde_json::from_str::<serde_json::Value>(line) {
            Ok(value) => out.push(value),
            Err(error) => return Err(format!("{}행을 해석하지 못했습니다: {error}", index + 1)),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report() -> ImportReport {
        ImportReport::new("테스트", "chat")
    }

    #[test]
    fn jsonl_turns_pair_user_messages_with_the_next_reply() {
        let mut report = report();
        let text = concat!(
            r#"{"user_name":"You","character_name":"미라","chat_metadata":{}}"#,
            "\n",
            r#"{"name":"You","is_user":true,"mes":"다시 왔어"}"#,
            "\n",
            r#"{"name":"You","is_user":true,"mes":"오래 됐지"}"#,
            "\n",
            r#"{"name":"미라","is_user":false,"mes":"그래, 3년이나 지났지."}"#,
            "\n",
            r#"{"name":"미라","is_user":false,"mes":"앉아요."}"#,
        );
        let turns = parse_chat(text, &mut report).expect("parse");
        assert_eq!(turns.len(), 2);
        assert_eq!(
            turns[0].player_action.as_deref(),
            Some("다시 왔어\n오래 됐지"),
            "consecutive user messages join"
        );
        assert_eq!(turns[0].narration, "그래, 3년이나 지났지.");
        assert_eq!(turns[1].player_action, None);
        assert!(turns[1].narration == "앉아요.");
    }

    #[test]
    fn wrapped_chat_object_is_accepted() {
        let mut report = report();
        let text = r#"{"user_name":"You","chat":[
            {"name":"You","is_user":true,"mes":"안녕"},
            {"name":"미라","is_user":false,"mes":"어서 와"}
        ]}"#;
        let turns = parse_chat(text, &mut report).expect("parse");
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].narration, "어서 와");
    }

    #[test]
    fn trailing_user_message_is_reported_and_dropped() {
        let mut report = report();
        let text = concat!(
            r#"{"name":"미라","is_user":false,"mes":"인사"}"#,
            "\n",
            r#"{"name":"You","is_user":true,"mes":"답장 없는 말"}"#,
        );
        let turns = parse_chat(text, &mut report).expect("parse");
        assert_eq!(turns.len(), 1);
        assert!(
            report
                .approximations
                .iter()
                .any(|note| note.contains("마지막 플레이어 메시지")),
            "{:?}",
            report.approximations
        );
    }

    #[test]
    fn a_file_without_character_messages_is_an_error() {
        let mut report = report();
        // A card-like JSON with neither `mes` nor `chat` gets guidance, not silence.
        let error = parse_chat(r#"{"user_name":"You"}"#, &mut report).unwrap_err();
        assert!(error.contains("채팅 내보내기가 아닙니다"), "{error}");

        // A JSONL file whose lines carry no character message at all.
        let error = parse_chat(
            r#"{"name":"You","is_user":true,"mes":"혼자 말만 함"}"#,
            &mut report,
        )
        .unwrap_err();
        assert!(error.contains("캐릭터 메시지"), "{error}");
    }

    #[test]
    fn risu_chat_ver2_pairs_user_actions_with_char_replies() {
        let mut report = report();
        let text = r#"{
            "type": "risuChat", "ver": 2,
            "data": {"message": [
                {"role": "user", "data": "오래됐지"},
                {"role": "char", "data": "그래, 3년이야."},
                {"role": "user", "data": "앉아도 될까"},
                {"role": "user", "data": "피곤해서"},
                {"role": "char", "data": "앉아요."},
                {"role": "char", "data": "", "isComment": true},
                {"role": "char", "data": "비홱성 메시지", "disabled": "allBefore"}
            ]}
        }"#;
        let turns = parse_chat(text, &mut report).expect("parse");
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0].player_action.as_deref(), Some("오래됐지"));
        assert_eq!(turns[0].narration, "그래, 3년이야.");
        assert_eq!(
            turns[1].player_action.as_deref(),
            Some("앉아도 될까\n피곤해서")
        );
        assert_eq!(turns[1].narration, "앉아요.");
        assert!(
            report
                .approximations
                .iter()
                .any(|note| note.contains("항목 2개")),
            "{:?}",
            report.approximations
        );
    }

    #[test]
    fn risu_all_chats_seeds_the_longest_conversation() {
        let mut report = report();
        let text = r#"{
            "type": "risuAllChats", "ver": 2,
            "data": [
                {"message": [{"role": "char", "data": "짧은 대화"}]},
                {"message": [
                    {"role": "user", "data": "안녕"},
                    {"role": "char", "data": "긴 대화의 시작"},
                    {"role": "char", "data": "두 번째 장면"}
                ]}
            ]
        }"#;
        let turns = parse_chat(text, &mut report).expect("parse");
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0].narration, "긴 대화의 시작");
        assert!(
            report
                .approximations
                .iter()
                .any(|note| note.contains("가장 많은 대화")),
            "{:?}",
            report.approximations
        );
    }

    #[test]
    fn risu_chat_ver1_is_rejected_with_guidance() {
        let mut report = report();
        let error = parse_chat(
            r#"{"type": "risuChat", "ver": 1, "data": {"message": []}}"#,
            &mut report,
        )
        .unwrap_err();
        assert!(error.contains("버전"), "{error}");
    }

    #[test]
    fn st_files_still_route_through_the_sillytavern_parser() {
        let mut report = report();
        // An ST object export must not be mistaken for a Risu one.
        let text = concat!(
            r#"{"chat": ["#,
            r#"{"name":"You","is_user":true,"mes":"ST 유저"},"#,
            r#"{"name":"미라","is_user":false,"mes":"ST 캐릭터"}"#,
            "]}"
        );
        let turns = parse_chat(text, &mut report).expect("parse");
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].narration, "ST 캐릭터");
    }
}
