#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../apps/story-nsh"
export STORYTUI_HOME
STORYTUI_HOME=$(mktemp -d "${TMPDIR:-/tmp}/story-nsh-test.XXXXXXXX")
trap 'rm -rf -- "$STORYTUI_HOME"' EXIT
nsh check .
nsh test App.tsx <<'STEPS'
await app.waitFor('비가 그친 뒤');
await app.press('즐겨찾기');
await app.waitFor('검색 결과가 없어요.');
await app.press('필터 지우기');
await app.press('label:비가 그친 뒤 즐겨찾기');
await app.waitFor('★');
await app.press('즐겨찾기');
await app.press('label:비가 그친 뒤 상세');
await app.press('편집');
await app.type('label:폴더','여름');
await app.type('label:태그','카페, 재회');
await app.press('변경 저장');
await app.waitFor('text:/#재회/');
await app.press('← 서재');
await app.press('폴더 · 여름');
await app.press('비가 그친 뒤');
await app.waitFor('다음 행동 고르기');
await app.press('다음 행동 고르기');
await app.waitFor('다음 행동');
await app.type('label:이야기 입력', '그동안 잘 지냈어?');
await app.press('채팅');
await app.waitFor('한유나');
await app.press('시네마');
await app.waitFor('label:이전 장면 보기 / 접기');
await app.press('소설');
await app.press('보내기');
await app.waitFor('text:/그동안 잘 지냈어/');
await app.waitFor('text:/2턴/');
await app.press('label:화면 설정');
await app.press('label:적용 범위');
await app.press('이 대화방만');
await app.press('label:글자 크기');
await app.press('크게');
await app.press('화면 적용');
await app.press('label:이야기 메뉴');
await app.press('진행·모듈');
await app.press('label:진행 방식');
await app.waitFor('자유 채팅');
await app.press('닫기');
await app.press('label:← 뒤로');
await app.waitFor('비가 그친 뒤');
await app.press('비가 그친 뒤');
await app.waitFor('text:/2턴/');
await app.waitFor('text:/그동안 잘 지냈어/');
await app.press('label:← 뒤로');
await app.press('label:비가 그친 뒤 상세');
await app.press('새 대화방');
await app.waitFor('기본 장면으로 시작');
await app.type('label:대화방 이름','비 오는 저녁');
await app.press('기본 장면으로 시작');
await app.waitFor('text:/1턴/');
await app.press('label:← 뒤로');
await app.waitFor('text:/대화방 2/');
await app.press('label:비가 그친 뒤 상세');
await app.press('이름 변경');
await app.type('label:새 방 이름','두 번째 밤');
await app.press('이름 저장');
await app.waitFor('text:/두 번째 밤/');
await app.press('삭제');
await app.press('대화 삭제');
await app.waitFor('대화방 1');
await app.press('기본 대화');
await app.waitFor('text:/그동안 잘 지냈어/');
STEPS
STORYTUI_HOME="$STORYTUI_HOME/preferences" nsh test Preferences.test.tsx
STORYTUI_HOME="$STORYTUI_HOME/tablet" nsh test Tablet.test.tsx
STORYTUI_HOME="$STORYTUI_HOME/scrolling" nsh test Scrolling.test.tsx
