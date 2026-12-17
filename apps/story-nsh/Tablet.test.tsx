import { expect, open, test } from "nsh/test";

test("tablet reader, conversation and cinema preserve a draft and use distinct columns", async () => {
  const app = await open("./App.tsx", {
    platform: "android",
    width: 1536,
    height: 1024,
    safeArea: { top: 40, bottom: 24, left: 0, right: 0 },
  });
  await app.waitFor("비가 그친 뒤");
  await app.press("비가 그친 뒤");
  await app.waitFor("다음 행동 고르기");
  const list = () => app.layout("id:reading-scroll")!;
  expect(list().x).toBeGreaterThan(480);
  await app.press("책갈피");
  await app.waitFor("책갈피 해제");
  await app.press("책갈피 해제");
  await app.waitFor("책갈피");
  await app.press("다음 행동 고르기");
  await app.waitFor("다음 행동");
  await app.type("label:이야기 입력", "아직 보내지 않은 문장");
  await app.press("채팅");
  await app.waitFor("추천 답장");
  expect(list().x).toBeGreaterThan(240);
  await app.press("label:대화 목록");
  expect(list().x).toBe(0);
  await app.press("시네마");
  await app.waitFor("label:다음 문단");
  expect(list().width).toBeGreaterThan(980);
  expect(app.layout("다음 행동")!.x).toBeGreaterThanOrEqual(
    list().x + list().width,
  );
  expect(app.layout("label:이야기 입력")!.x).toBeGreaterThanOrEqual(
    list().x + list().width,
  );
  await app.press("접기");
  await app.waitFor("펼치기");
  await app.press("펼치기");
  await app.press("label:다음 문단");
  await app.waitFor("text:/2 \\/ 3/");
  await app.press("label:이전 장면 보기 / 접기");
  await app.waitFor("text:/지난 장면/");
  await app.press("label:이전 대화 접기");
  await app.waitFor("text:/2 \\/ 3/");
  await app.press("소설");
  await app.press("보내기");
  await app.waitFor("text:/아직 보내지 않은 문장/");
  await app.press("label:화면 설정");
  await app.waitFor("대화와 선택지");
  await app.press("모델과 생성");
  await app.waitFor("오프라인 내장 엔진");
  await app.press("데이터 관리");
  await app.waitFor("text:/암호화되지/");
});
