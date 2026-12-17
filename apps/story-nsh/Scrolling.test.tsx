import { expect, open, test } from "nsh/test";

test("long chats reopen at the end and preserve the reading position across modes", async () => {
  const app = await open("./App.tsx", {
    platform: "linux",
    width: 936,
    height: 490,
    reducedMotion: true,
  });
  await app.waitFor("비가 그친 뒤");
  await app.press("비가 그친 뒤");
  await app.waitFor("다음 행동 고르기");
  await app.press("채팅");
  await app.waitFor("추천 답장");
  const scroll = "id:reading-scroll";
  const end = () => app.layout(scroll)!.y + app.layout(scroll)!.height;
  for (let i = 1; i <= 18; i++) {
    await app.type("label:이야기 입력", `산책 이야기 ${i}`);
    await app.press("보내기");
    await app.waitFor(`산책 이야기 ${i}`);
    await app.waitFor("추천 답장");
  }
  await app.press("label:← 뒤로");
  await app.waitFor("서재");
  await app.press("비가 그친 뒤");
  await app.waitFor("추천 답장");
  const marker = () => app.layout("추천 답장")!.y;
  expect(marker()).toBeLessThan(end());
  expect(app.count("text:/산책 이야기 1$/")).toBe(0);
  await app.scroll(scroll, -1400);
  expect(marker()).toBeGreaterThan(end());
  const visible = () =>
    app
      .texts()
      .filter((t) => t.includes("산책 이야기") && t.length < 35)
      .filter((t) => {
        const row = app.layout(t);
        return (
          row && row.y + row.height > app.layout(scroll)!.y && row.y < end()
        );
      });
  const before = visible();
  expect(before.length).toBeGreaterThan(0);
  for (const mode of ["소설", "시네마", "채팅"]) await app.press(mode);
  expect(marker()).toBeGreaterThan(end());
  expect(visible().some((t) => before.includes(t))).toBe(true);
  await app.press("맨 아래로 ↓");
  expect(marker()).toBeLessThan(end());
  await app.scroll(scroll, -20000);
  await app.waitFor("오프닝");
});
