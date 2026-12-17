import { expect, open, test } from "nsh/test";

test("library defaults apply to new characters independently of gameplay and survive reopening", async () => {
  const app = await open("./App.tsx", {
    platform: "android",
    width: 390,
    height: 844,
  });
  await app.waitFor("비가 그친 뒤");
  await app.press("label:설정");
  await app.press("label:시작 화면");
  await app.press("label:시작 화면 채팅");
  await app.press("label:글자 크기");
  await app.press("label:글자 크기 크게");
  await app.press("화면 적용");
  await app.waitFor("서재");
  await app.press("label:설정");
  await app.waitFor("크게");
  await app.press("대화와 선택지");
  await app.press("label:위험도 표시");
  await app.press("label:위험도 표시 끄기");
  await app.press("변경 사항 적용");
  await app.waitFor("서재");
  await app.press("비가 그친 뒤");
  await app.waitFor("추천 답장");
  await app.press("시네마");
  await app.waitFor("다음 행동");
  expect(app.count("text:/^위험 /")).toBe(0);
  expect(app.layout("다음 행동")!.y).toBeGreaterThan(
    app.layout("label:다음 문단")!.y,
  );
  await app.press("소설");
  await app.waitFor("다음 행동 고르기");
  expect(app.layout("id:reading-scroll")!.width).toBe(390);
});
