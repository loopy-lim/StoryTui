import { expect, open, test } from "nsh/test";

test("settings connect ChatGPT, Antigravity and a Z.ai server without leaving the screen", async () => {
  const app = await open("./App.tsx", {
    platform: "android",
    width: 390,
    height: 844,
  });
  await app.waitFor("비가 그친 뒤");
  await app.press("label:설정");
  await app.press("모델과 생성");
  await app.press("label:이야기 엔진");
  await app.press("label:이야기 엔진 ChatGPT 구독");
  await app.waitFor("ChatGPT로 계속하기");
  await app.waitFor("ChatGPT 모델 목록 불러오기");
  expect(app.count("text:/API 키/")).toBe(0);
  await app.failOpenUrls("https://auth.openai.com/*");
  await app.press("ChatGPT로 계속하기");
  await app.waitFor("브라우저에서 로그인을 완료하면 앱으로 돌아와요.");
  await app.waitFor("로그인 링크 열기");
  const opened = app.openedUrls();
  expect(opened.length).toBe(1);
  expect(opened[0]).toMatch(
    /^https:\/\/auth\.openai\.com\/api\/accounts\/authorize\?/,
  );
  expect(opened[0]).toContain("client_id=dynamic_agent_client");
  expect(opened[0]).toContain("agent_name_hint=StoryTUI");
  expect(opened[0]).toContain(
    "redirect_uri=http%3A%2F%2F127.0.0.1%3A",
  );
  // A later native command must not tear the pending attempt down, and a
  // second request replaces the pending one instead of refusing it.
  await app.press("ChatGPT 모델 목록 불러오기");
  await app.waitFor("text:/ChatGPT에 로그인하지 않았어요/");
  await app.waitFor("브라우저에서 로그인을 완료하면 앱으로 돌아와요.");
  await app.press("로그인 취소");
  await app.waitFor("ChatGPT로 계속하기");
  await app.press("ChatGPT로 계속하기");
  await app.waitFor("로그인 취소");
  expect(app.openedUrls().length).toBe(2);
  await app.press("label:이야기 엔진");
  await app.press("label:이야기 엔진 Antigravity CLI · 데스크톱");
  await app.waitFor("Antigravity 모델 목록 불러오기");
  expect(app.count("text:/데스크톱에서만 작동/")).toBe(1);
  await app.press("label:이야기 엔진");
  await app.press("label:이야기 엔진 OpenAI 호환 서버");
  await app.press("label:서버 프리셋");
  await app.press("label:서버 프리셋 Z.ai GLM");
  expect(app.count("text:/^Z\\.ai GLM$/")).toBeGreaterThan(0);
  await app.waitFor("서버 주소");
  expect(app.value("label:서버 주소")).toBe("https://api.z.ai/api/paas/v4");
  await app.clear("label:서버 주소");
  await app.type("label:서버 주소", "https://example.test/v1");
  await app.press("label:서버 프리셋");
  await app.waitFor("label:서버 프리셋 직접 입력");
  await app.press("label:서버 프리셋 직접 입력");
  expect(app.value("label:서버 주소")).toBe("https://example.test/v1");
  await app.press("label:서버 프리셋");
  await app.press("label:서버 프리셋 Z.ai GLM");
  await app.press("label:서버 프리셋");
  await app.press("label:서버 프리셋 직접 입력");
  expect(app.value("label:서버 주소")).toBe("");
  expect(app.count("text:/^직접 입력$/")).toBeGreaterThan(0);
});
