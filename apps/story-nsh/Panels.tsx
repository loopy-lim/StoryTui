import { Image, Scroll, Text, View, openUrl, signal, windowSize } from "nsh";
import { select, PreferenceNav, PreferenceTitle } from "./Preferences";
import { FolioStatusRow } from "./StoryShared";
import { Button, Input } from "nsh/base";
import type { Props } from "./state";

type PanelProps = Props & { name: () => string };
const titles: Record<string, string> = {
  menu: "이야기 메뉴",
  appearance: "화면 설정",
  settings: "설정",
  backup: "백업 · 데이터 이전",
  modules: "진행·모듈",
  gallery: "이미지",
  journal: "인물·기억·로어북",
  edit: "본문 편집",
};
function action(label: string, press: () => void, primary = false) {
  return (
    <Button
      class="items-start justify-center px-2 py-3 min-h-[46px] hover:bg-muted"
      onPress={press}
    >
      <Text
        class={
          primary
            ? "text-primary font-semibold text-base"
            : "text-foreground text-base"
        }
      >
        {label}
      </Text>
    </Button>
  );
}
function heading(label: string) {
  return (
    <Text class="text-foreground font-semibold text-lg mt-3">{label}</Text>
  );
}
function hint(label: string) {
  return <Text class="text-muted-foreground text-sm">{label}</Text>;
}
function field(
  label: string,
  initial: string,
  change: (s: string) => void,
  secret = false,
  multi = false,
  shared?: ReturnType<typeof signal<string>>,
) {
  const own = signal(initial);
  const value = shared ?? own;
  return (
    <View class="gap-1">
      <Text class="text-foreground text-sm">{label}</Text>
      <Input
        accessibilityLabel={label}
        class="text-foreground text-base border-b border-input py-2"
        style={{ minHeight: multi ? 100 : 40 }}
        multiline={multi}
        masked={secret}
        placeholder={label}
        value={value()}
        onChange={(e) => {
          value.set(e.value);
          change(e.value);
        }}
      />
    </View>
  );
}
function toggle(label: string, initial: boolean, change: (b: boolean) => void) {
  return select(
    label,
    [
      [true, "켜기"],
      [false, "끄기"],
    ],
    initial,
    change,
  );
}
function Appearance(p: Props) {
  const l = { ...p.state().layout, roomOnly: p.state().roomOnly };
  return (
    <View>
      {hint("기본 화면")}
      {select<typeof l.mode>(
        p.state().story ? "읽기 방식" : "시작 화면",
        [
          ["chat", "채팅"],
          ["reader", "소설"],
          ["visual_novel", "시네마"],
        ],
        l.mode,
        (x) => (l.mode = x),
      )}
      <View class="mt-7">{hint("본문")}</View>
      {select(
        "글꼴",
        [
          [-1, "고딕"],
          [0, "화면 기본"],
          [1, "명조"],
        ],
        l.font,
        (x) => (l.font = x),
      )}
      {select(
        "글자 크기",
        [
          [-1, "작게"],
          [0, "보통"],
          [1, "크게"],
        ],
        l.size,
        (x) => (l.size = x),
      )}
      {select(
        "줄 간격",
        [
          [-1, "좁게"],
          [0, "보통"],
          [1, "넓게"],
        ],
        l.leading,
        (x) => (l.leading = x),
      )}
      {select(
        "배경 밝기",
        [
          [-1, "어둡게"],
          [0, "화면 기본"],
          [1, "밝게"],
        ],
        l.light,
        (x) => (l.light = x),
      )}
      <If when={p.state().story}>
        {select(
          "적용 범위",
          [
            [false, "이 캐릭터 기본값"],
            [true, "이 대화방만"],
          ],
          l.roomOnly,
          (x) => (l.roomOnly = x),
        )}
      </If>
      <View class="py-5">
        {hint("대화방에서 따로 지정한 설정이 있으면 먼저 적용합니다.")}
      </View>
      {action(
        "화면 적용",
        () => {
          p.send("appearance", l);
          p.panel("");
        },
        true,
      )}
    </View>
  );
}
type Engine = "builtin" | "server" | "chatgpt" | "antigravity";
type ChatgptView = {
  status: "none" | "pending" | "connected" | "error";
  email?: string | null;
  sharing: boolean;
  url?: string | null;
  error?: string | null;
};
function modelList(
  p: Props,
  engine: () => string,
  chosen: () => string,
  choose: (model: string) => void,
) {
  const listed = () => p.state().settings.tools.modelsEngine === engine();
  return (
    <If when={listed() && p.state().settings.tools.models?.length}>
      <View class="gap-1">
        <Each of={p.state().settings.tools.models}>
          {(m) => (
            <Button
              accessibilityLabel={`모델 ${String(m())}`}
              selected={chosen() === m()}
              class="items-start px-4 py-3"
              classList={{ "border-l-2 border-primary": chosen() === m() }}
              onPress={() => choose(String(m()))}
            >
              <Text
                class={
                  chosen() === m()
                    ? "text-primary font-medium text-base"
                    : "text-muted-foreground text-base"
                }
              >
                {String(m())}
              </Text>
            </Button>
          )}
        </Each>
      </View>
    </If>
  );
}
function ChatgptConnection(p: Props) {
  const view = () => p.state().settings.tools.chatgpt as ChatgptView;
  const fallback = () => view().url;
  return (
    <View class="gap-3">
      <If when={view().status === "none"}>
        {hint(
          "브라우저에서 ChatGPT 계정으로 로그인하고 'Use your ChatGPT plan'을 허용하세요. Plus·Pro·Business 요금제의 Codex 사용량 안에서 이야기를 생성해요.",
        )}
        {action("ChatGPT로 계속하기", () => p.send("chatgptLogin"), true)}
      </If>
      <If when={view().status === "pending"}>
        <Text class="text-foreground text-base">
          브라우저에서 로그인을 완료하면 앱으로 돌아와요.
        </Text>
        <If when={fallback()}>
          {hint("브라우저를 자동으로 열지 못했어요.")}
          {action("로그인 링크 열기", () =>
            openUrl(fallback() ?? "").catch(() => {}),
          )}
        </If>
        {action("로그인 취소", () => p.send("chatgptCancel"))}
      </If>
      <If when={view().status === "connected"}>
        <Text class="text-foreground font-medium text-base">
          {view().email ?? "ChatGPT 계정"}
        </Text>
        {hint(
          view().sharing
            ? "ChatGPT 플랜 사용이 허용되었어요."
            : "계정은 연결되었지만 플랜 사용이 꺼져 있어요. 연결을 해제한 뒤 다시 로그인해 허용하세요.",
        )}
        {action("ChatGPT 사용량 관리", () =>
          openUrl("https://chatgpt.com/#settings/Usage").catch(() => {}),
        )}
        {action("연결 해제", () => p.send("chatgptLogout"))}
      </If>
      <If when={view().status === "error"}>
        <Text class="text-foreground text-base">{view().error}</Text>
        {action("다시 시도", () => p.send("chatgptLogin"), true)}
      </If>
    </View>
  );
}
function Settings(p: Props) {
  const s = JSON.parse(JSON.stringify(p.state().settings));
  const engines = (p.state().settings.engines ?? []) as [Engine, string][];
  const presets = (p.state().settings.serverPresets ?? []) as [
    string,
    string,
  ][];
  const more = signal(false),
    images = signal(false),
    engine = signal<Engine>(s.mode);
  const chatgptModel = signal(String(s.chatgpt_model ?? "")),
    antigravityModel = signal(String(s.antigravity_model ?? "")),
    address = signal(String(s.base_url ?? ""));
  let profile = "";
  const text = (obj: any, key: string, label: string) =>
    field(label, String(obj[key] ?? ""), (v) => (obj[key] = v));
  const save = () => {
    p.send("settings", s);
    delete s.mainKey;
    delete s.auxKey;
    delete s.imageKey;
  };
  return (
    <View class="gap-4">
      {select<Engine>(
        "이야기 엔진",
        engines,
        s.mode,
        (x) => {
          s.mode = x;
          engine.set(x);
        },
      )}
      <If when={engine() === "server"}>
        <View class="gap-3">
          {select(
            "서버 프리셋",
            [...presets, ["", "직접 입력"]],
            s.base_url,
            (v) => {
              // "직접 입력" clears a preset but keeps a hand-typed address.
              if (v || presets.some(([preset]) => preset === address())) {
                address.set(v);
              }
              s.base_url = address();
            },
            // Any address that is not a preset reads as "직접 입력".
            () => presets.find(([preset]) => preset === address())?.[0] ?? "",
          )}
          {field("서버 주소", "", (v) => (s.base_url = v), false, false, address)}
          {text(s, "model", "모델 ID")}
          {field("API 키 · 선택", "", (v) => (s.mainKey = v), true)}
          {hint("키는 앱을 종료하거나 서버 주소를 바꾸면 지워집니다.")}
          {action("저장된 서버의 모델 목록", () => p.send("models", "server"))}
          <If when={p.state().settings.tools.modelsEngine === "server"}>
          <Each of={p.state().settings.tools.models}>
            {(m) => <Text class="text-foreground">{String(m())}</Text>}
          </Each>
          </If>
        </View>
      </If>
      <If when={engine() === "chatgpt"}>
        <View class="gap-3">
          <ChatgptConnection {...p} />
          {action("ChatGPT 모델 목록 불러오기", () =>
            p.send("models", "chatgpt"),
          )}
          {modelList(p, () => "chatgpt", chatgptModel, (m) => {
            chatgptModel.set(m);
            s.chatgpt_model = m;
          })}
          {hint(
            "온도·Top P·최대 토큰은 이 연결에서 서버가 정하므로 보내지 않아요.",
          )}
        </View>
      </If>
      <If when={engine() === "antigravity"}>
        <View class="gap-3">
          {hint(
            "설치된 Antigravity CLI(`agy`)를 헤드리스 모드로 불러내 한 턴을 집필해요. 데스크톱에서만 작동하고, 먼저 터미널에서 `agy`로 로그인해야 해요. 빈 폴더에서 글만 쓰도록 요청하지만 도구 권한은 CLI의 설정을 따라요. 확실히 막으려면 CLI 설정의 허용 규칙을 비워 두세요.",
          )}
          {action("Antigravity 모델 목록 불러오기", () =>
            p.send("models", "antigravity"),
          )}
          {modelList(p, () => "antigravity", antigravityModel, (m) => {
            antigravityModel.set(m);
            s.antigravity_model = m;
          })}
        </View>
      </If>
      {select(
        "집필 과정",
        [
          ["single", "한국어 단일 생성"],
          ["director_writer", "감독 + 작가"],
          ["translate", "번역"],
        ],
        s.pipeline,
        (v) => (s.pipeline = v),
      )}
      {action("역할별 모델 세부 설정", () => more.set(!more()))}
      <If when={more()}>
        <View class="gap-3">
          {text(s, "auxiliary_url", "보조 서버 주소")}
          {text(s, "auxiliary_model", "보조 모델")}
          {field("보조 API 키", "", (v) => (s.auxKey = v), true)}
          {text(s.models, "director", "감독")}
          {text(s.models, "writer", "작가")}
          {text(s.models, "choice", "선택지")}
          {text(s.models, "translator", "번역")}
          {field(
            "온도",
            String(s.temperature),
            (v) => (s.temperature = Number(v)),
          )}
          {field(
            "Top P",
            String(s.sampling.top_p),
            (v) => (s.sampling.top_p = Number(v)),
          )}
          {field(
            "최대 출력 토큰",
            String(s.sampling.max_tokens),
            (v) => (s.sampling.max_tokens = Number(v)),
          )}
          {toggle(
            "스트리밍",
            s.sampling.stream,
            (v) => (s.sampling.stream = v),
          )}
        </View>
      </If>
      {action("이미지 생성 설정", () => images.set(!images()))}
      <If when={images()}>
        <View class="gap-3">
          {select(
            "이미지 서버",
            [
              [false, "OpenAI"],
              [true, "Stable Diffusion WebUI"],
            ],
            s.images.webui,
            (v) => (s.images.webui = v),
          )}
          {text(s.images, "base_url", "이미지 서버 주소")}
          {field("이미지 API 키", "", (v) => (s.imageKey = v), true)}
          {text(s.images, "model", "이미지 모델")}
          {text(s.images, "size", "크기")}
          {text(s.images, "style", "스타일")}
          {text(s.images, "negative", "네거티브 프롬프트")}
          {text(s.images, "steps", "스텝")}
          {text(s.images, "cfg", "CFG")}
          {text(s.images, "seed", "시드")}
          {toggle(
            "수동 삽화 배치",
            s.manual_images,
            (v) => (s.manual_images = v),
          )}
        </View>
      </If>
      {toggle(
        "하드웨어 키보드",
        s.hardware_keyboard,
        (v) => (s.hardware_keyboard = v),
      )}
      {action("설정 저장", save, true)}
      {heading("모델 프리셋")}
      {field("프리셋 이름", "", (v) => (profile = v))}
      {action("저장된 설정으로 프리셋 추가", () => p.send("profile", profile))}
      <Each of={p.state().settings.profiles}>
        {(item, i) =>
          action(String((item() as any).name) + " 불러오기", () => {
            p.send("loadProfile", i());
            p.panel("");
          })
        }
      </Each>
    </View>
  );
}
function Backup(p: Props) {
  const tools = () => p.state().settings.tools;
  let settings = false;
  return (
    <View class="gap-4">
      {hint("백업은 암호화되지 않습니다. 대화와 이미지가 포함돼요.")}
      {action("전체 서재 백업", () => p.send("backup"), true)}
      <Each of={p.state().packs}>
        {(pack) =>
          action(pack().title + " 백업", () => p.send("backup", pack().id))
        }
      </Each>
      {heading("StoryTUI · RisuAI 가져오기")}
      {action("백업 파일 선택…", () => p.send("pickBackup"))}
      <Text class="text-foreground">{tools().transfer}</Text>
      <If when={tools().backup}>
        <View class="gap-3">
          <Text class="text-foreground">{tools().backup?.title}</Text>
          <Text class="text-foreground">{tools().backup?.details}</Text>
          <Text class="text-destructive">
            {tools().backup?.warnings.join("\n")}
          </Text>
          <If when={tools().backup?.settings}>
            {toggle("설정도 가져오기", false, (v) => (settings = v))}
          </If>
          {action("복원하기", () => p.send("restore", settings), true)}
        </View>
      </If>
    </View>
  );
}
function Modules(p: Props) {
  const play = { ...p.state().settings.tools.play };
  const tools = () => p.state().settings.tools;
  return (
    <View class="gap-4">
      {select(
        "진행 방식",
        [
          ["Chat", "자유 채팅"],
          ["Mixed", "선택지 혼합"],
          ["Novel", "인터랙티브 소설"],
        ],
        play.mode,
        (x) => (play.mode = x),
      )}
      {select(
        "추천 개수",
        [
          [1, "1개"],
          [2, "2개"],
          [3, "3개"],
          [4, "4개"],
          [5, "5개"],
        ],
        play.count,
        (x) => (play.count = x),
      )}
      {toggle(
        "추천 선택지 자동 표시",
        play.automatic,
        (v) => (play.automatic = v),
      )}
      {toggle("선택 후 문장 편집", play.edit, (v) => (play.edit = v))}
      {toggle("위험도 표시", play.risk, (v) => (play.risk = v))}
      {field("선택지 작성 지침", play.prompt, (v) => (play.prompt = v))}
      {field(
        "고정 행동 · 한 줄에 하나",
        play.fixed,
        (v) => (play.fixed = v),
        false,
        true,
      )}
      {action(
        "변경 사항 적용",
        () => {
          p.send("play", play);
          p.panel("");
        },
        true,
      )}
      {heading("모듈 관리")}
      {action("모듈 설치·업데이트…", () => p.send("install", false))}
      {action("카드 내장 모듈", () => p.send("install", true))}
      <Each of={tools().modules}>
        {(item, i) => {
          const m = () => item() as any;
          const run = (op: string) => p.send("module", { index: i(), op });
          return (
            <View class="gap-2 border-t border-border py-3">
              <Text class="text-foreground font-semibold">
                {m().name} ·{" "}
                {m().scope === "room"
                  ? "이 대화방"
                  : m().scope === "story"
                    ? "이 캐릭터"
                    : "전체"}
              </Text>
              <Text class="text-muted-foreground">
                {m().warnings.join("\n")}
              </Text>
              <If when={m().script}>
                {hint(
                  "스크립트가 본문과 변수를 수정합니다. 변경된 내용은 다음 모델 요청에 포함될 수 있어요.",
                )}
              </If>
              <View class="flex-row flex-wrap gap-2">
                <If
                  when={m().enabled}
                  else={action(
                    m().script ? "권한 허용하고 켜기" : "켜기",
                    () => run("enable"),
                    true,
                  )}
                >
                  {action("끄기", () => run("disable"))}
                </If>
                {action("전체", () => run("global"))}
                {action("이 캐릭터", () => run("story"))}
                {action("이 대화방", () => run("room"))}
                {action("위로", () => run("up"))}
                {action("내보내기", () => run("export"))}
                {action("제거", () => run("delete"))}
              </View>
            </View>
          );
        }}
      </Each>
      {heading("소지품")}
      <Each of={tools().inventory}>
        {(v) => (
          <Text class="text-foreground">{(v() as string[]).join(" × ")}</Text>
        )}
      </Each>
    </View>
  );
}
function Gallery(p: Props) {
  const tools = () => p.state().settings.tools;
  let prompt = "";
  return (
    <View class="gap-4">
      {field("그릴 장면", prompt, (v) => (prompt = v), false, true)}
      {hint(
        "생성 버튼을 누르면 설정한 이미지 서버에 요청하며 비용이 발생할 수 있습니다.",
      )}
      <If
        when={tools().generating}
        else={action("이미지 생성", () => p.send("generate", prompt), true)}
      >
        {action("생성 취소", () => p.send("cancelImage"))}
      </If>
      <Text class="text-muted-foreground">{tools().imageStatus}</Text>
      {action("에셋 추가…", () => p.send("addAsset"))}
      <Each of={tools().assets}>
        {(item) => {
          const a = () => item() as any;
          return (
            <View class="gap-2">
              <Image
                src={a().src}
                style={{ height: 200, width: "100%", objectFit: "contain" }}
              />
              <Text class="text-foreground">{a().name}</Text>
              {action("최근 턴에 삽화 넣기", () => p.send("place", a().id))}
            </View>
          );
        }}
      </Each>
    </View>
  );
}
function Menu(p: Props) {
  const confirm = signal("");
  const run = (a: string, v?: unknown) => {
    p.send(a, v);
    p.panel("");
  };
  const slots = () => p.state().settings.tools.slots;
  return (
    <View class="gap-3">
      <If when={p.state().story}>{(s) => <FolioStatusRow story={s()} />}</If>
      <View class="flex-row flex-wrap gap-2">
        {action("화면 설정", () => p.panel("appearance"))}
        {action("진행·모듈", () => p.panel("modules"))}
        {action("이미지", () => p.panel("gallery"))}
        <If when={p.state().story?.undo && !p.state().story?.busy}>
          {action("되돌리기", () => run("undo"))}
        </If>
      </View>
      {action("이어쓰기", () => run("continue"))}
      {action("인물끼리 대화", () => run("scene"))}
      {action("다시 쓰기", () => run("retry"))}
      {action("이전 버전", () => run("variant", -1))}
      {action("다음 버전", () => run("variant", 1))}
      {action("본문 편집", () => p.panel("edit"))}
      {action("인물·기억·로어북…", () => p.panel("journal"))}
      {action("설정…", () => p.panel("settings"))}
      {heading("저장 · 불러오기")}
      {["slot-1", "slot-2", "slot-3"].map((id, i) => (
        <View class="flex-row gap-2 items-center">
          <Text class="text-foreground flex-1">저장 {i + 1}</Text>
          {action("저장", () =>
            slots().includes(id) ? confirm.set(id) : run("save", { id }),
          )}
          <If when={slots().includes(id)}>
            {action("불러오기", () => run("load", id))}
          </If>
          <If when={confirm() === id}>
            {action(
              "덮어쓰기",
              () => run("save", { id, overwrite: true }),
              true,
            )}
          </If>
        </View>
      ))}
      {action("처음부터 다시 시작", () => confirm.set("restart"))}
      <If when={confirm() === "restart"}>
        {action("현재 진행을 덮어쓰고 시작", () => run("restart"), true)}
      </If>
      {action("홈으로", () => run("back"))}
    </View>
  );
}
function Journal(p: Props) {
  const data = () => p.state().settings.tools.journal;
  return (
    <View class="gap-3">
      {heading("기억")}
      <Each of={data()[0]}>
        {(m) => (
          <Text class="text-foreground">
            {(m() as any).interpretation ?? (m() as any).kind}
          </Text>
        )}
      </Each>
      {heading("로어북")}
      <Each of={data()[1]}>
        {(item) => {
          const e = () => item() as any;
          return (
            <View class="gap-2">
              <Text class="text-foreground">{e().content}</Text>
              <Button onPress={() => p.send("lore", e().id)}>
                <Text class="text-primary">
                  {e().enabled ? "끄기" : "켜기"}
                </Text>
              </Button>
            </View>
          );
        }}
      </Each>
    </View>
  );
}
function Editor(p: Props) {
  return (
    <View class="gap-4">
      <Each of={p.state().story?.history.filter((h) => h.id)}>
        {(b) => {
          let text = b().text;
          return (
            <View class="gap-2">
              {field(`${b().turn}턴`, text, (v) => (text = v), false, true)}
              {action("본문 저장", () => {
                p.send("edit", { id: b().id, text });
                p.panel("");
              })}
            </View>
          );
        }}
      </Each>
    </View>
  );
}
export function Panels(p: PanelProps) {
  const category = signal(0);
  const preferences = () =>
    p.name() === "settings" || p.name() === "appearance";
  return (
    <View class="bg-background flex-1">
      <View class="flex-row items-center px-4 py-2 border-b border-border">
        <Text class="text-foreground text-lg font-semibold flex-1">
          {titles[p.name()]}
        </Text>
        {action("닫기", () => p.panel(""))}
      </View>
      <View
        class="flex-1 min-h-0"
        classList={{ "flex-row": windowSize().width >= 760 }}
      >
        <If when={preferences()}>
          <PreferenceNav index={category} change={category.set} />
        </If>
        <Scroll style={{ flex: 1 }} keyboardShouldPersistTaps="handled">
          <View
            style={{
              width: "100%",
              maxWidth: preferences() ? 892 : 700,
              alignSelf: "center",
              padding: windowSize().width >= 760 ? 36 : 18,
              gap: 12,
              paddingBottom: 60,
            }}
          >
            <If when={preferences()}>
              <PreferenceTitle index={category()} />
              <If when={category() === 0}>
                <Appearance {...p} />
              </If>
              <If when={category() === 1}>
                <Modules {...p} />
              </If>
              <If when={category() === 2}>
                <Settings {...p} />
              </If>
              <If when={category() === 3}>
                <Backup {...p} />
              </If>
            </If>
            <If when={p.name() === "menu"}>
              <Menu {...p} />
            </If>
            <If when={p.name() === "modules"}>
              <Modules {...p} />
            </If>
            <If when={p.name() === "gallery"}>
              <Gallery {...p} />
            </If>
            <If when={p.name() === "journal"}>
              <Journal {...p} />
            </If>
            <If when={p.name() === "backup"}>
              <Backup {...p} />
            </If>
            <If when={p.name() === "edit"}>
              <Editor {...p} />
            </If>
          </View>
        </Scroll>
      </View>
    </View>
  );
}
