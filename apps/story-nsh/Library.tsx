import { Image, Scroll, Text, View, computed, signal, windowSize } from "nsh";
import { Input } from "nsh/base";
import type { Pack, Props, Room } from "./state";

const ink = "#192737",
  muted = "#596b7d",
  blue = "#225a89",
  line = "#d7dfe5";
const narrow = () => windowSize().width < 640;
function button(
  label: string | (() => string),
  run: () => void,
  primary: boolean | (() => boolean) = false,
) {
  const title = () => (typeof label === "string" ? label : label());
  const active = () => (typeof primary === "boolean" ? primary : primary());
  return (
    <View
      role="button"
      accessibilityLabel={title()}
      onPress={run}
      style={{
        backgroundColor: active() ? blue : "#edf2f6",
        paddingHorizontal: narrow() ? 9 : 13,
        paddingVertical: 10,
        borderRadius: 8,
      }}
    >
      <Text style={{ color: active() ? "white" : blue, fontSize: 14 }}>
        {title()}
      </Text>
    </View>
  );
}
function input(
  label: string,
  initial = "",
  multi = false,
  text = signal(initial),
) {
  return {
    text,
    field: (
      <Input
        accessibilityLabel={label}
        placeholder={label}
        value={text()}
        onChange={(e) => text.set(e.value)}
        multiline={multi}
        style={{
          minHeight: multi ? 110 : 42,
          backgroundColor: "#f1f4f7",
          color: ink,
          borderRadius: 8,
          paddingHorizontal: 12,
          paddingVertical: 10,
        }}
      />
    ),
  };
}
function Cover(p: { pack: Pack; height: number }) {
  const failed = signal("");
  return (
    <View
      style={{
        height: p.height,
        overflow: "hidden",
        borderRadius: 10,
        backgroundColor: "#223951",
        alignItems: "center",
        justifyContent: "center",
      }}
    >
      <If
        when={p.pack.cover && failed() !== p.pack.cover}
        else={
          <Text style={{ color: "#e4eff8", fontSize: 36, fontFamily: "serif" }}>
            {Array.from(p.pack.title.trim())[0] || "✦"}
          </Text>
        }
      >
        <Image
          src={p.pack.cover}
          onError={() => failed.set(p.pack.cover)}
          style={{ width: "100%", height: "100%", objectFit: "cover" }}
        />
      </If>
    </View>
  );
}
function Greeting(p: Props) {
  const name = input("대화방 이름");
  const start = (index: number) =>
    p.send("greeting", { name: name.text(), index });
  return (
    <View class="gap-4">
      <Text style={{ fontSize: 25, color: ink }}>
        {p.state().newRoom ? "새 대화방" : "첫 장면 선택"}
      </Text>
      <If when={p.state().newRoom}>{name.field}</If>
      {button("기본 장면으로 시작", () => start(0), true)}
      <Each of={p.state().greetings ?? []}>
        {(g, i) => button(g(), () => start(i() + 1))}
      </Each>
      {button("취소", () => start(-1))}
    </View>
  );
}
function Editor(p: Props & { pack: Pack; close: () => void }) {
  const a = p.pack;
  const fields = {
    name: input("이름", a.title),
    author: input("만든 사람", a.author),
    folder: input("폴더", a.folder),
    tags: input("태그", a.tags.join(", ")),
    description: input("설명", a.description, true),
  };
  const error = computed(() => {
    const n = Array.from(fields.name.text().trim()).length;
    if (!n || n > 120) return "이름을 1~120자로 입력하세요.";
    if (Array.from(fields.description.text()).length > 20000)
      return "설명은 2만 자까지 저장할 수 있어요.";
    return "";
  });
  return (
    <View class="gap-3">
      <Text style={{ color: ink, fontSize: 24 }}>캐릭터 편집</Text>
      <If when={error()}>
        <Text style={{ color: "#9c332b" }}>{error()}</Text>
      </If>
      <Each of={Object.values(fields)}>
        {(f, i) => (
          <View class="gap-1">
            <Text style={{ color: muted }}>
              {["이름", "만든 사람", "폴더", "태그 · 쉼표로 구분", "설명"][i()]}
            </Text>
            {f().field}
          </View>
        )}
      </Each>
      <View class="flex-row gap-2">
        {button("취소", p.close)}
        {button(
          "변경 저장",
          () => {
            if (error()) return;
            p.send("editPack", {
              id: a.id,
              ...Object.fromEntries(
                Object.entries(fields).map(([k, v]) => [k, v.text()]),
              ),
            });
            p.close();
          },
          true,
        )}
      </View>
    </View>
  );
}
function relativeTime(saved: number): string {
  const minutes = Math.max(0, Math.floor((Date.now() - saved * 1000) / 60_000));
  if (minutes < 1) return "방금 전";
  if (minutes < 60) return `${minutes}분 전`;
  if (minutes < 1440) return `${Math.floor(minutes / 60)}시간 전`;
  if (minutes < 10_080) return `${Math.floor(minutes / 1440)}일 전`;
  const date = new Date(saved * 1000);
  return `${date.getFullYear()}.${date.getMonth() + 1}.${date.getDate()}`;
}
function RoomLine(p: Props & { id: string; r: Room }) {
  const op = signal("");
  const name = input("새 방 이름", p.r.name);
  const invalid = () =>
    !name.text().trim() || Array.from(name.text().trim()).length > 60;
  const send = (action: string) => {
    if (action === "rename" && invalid()) return;
    p.send(action, { id: p.id, room: p.r.id, name: name.text() });
    op.set("");
  };
  return (
    <View
      class="gap-2"
      style={{ borderTopWidth: 1, borderColor: line, paddingVertical: 12 }}
    >
      <View class="flex-row items-center gap-2 flex-wrap">
        <View
          role="button"
          onPress={() => send("room")}
          style={{ flex: 1, minWidth: 100, gap: 4 }}
        >
          <Text style={{ fontSize: 17, color: ink }}>{p.r.name}</Text>
          <Text style={{ fontSize: 13, color: muted }}>
            {[relativeTime(p.r.saved), p.r.scene].filter(Boolean).join(" · ")}
          </Text>
        </View>
        <If when={!p.r.default && !op()}>
          {button("이름 변경", () => {
            name.text.set(p.r.name);
            op.set("rename");
          })}
          {button("삭제", () => op.set("deleteRoom"))}
        </If>
      </View>
      <If when={op()}>
        <If
          when={op() === "rename"}
          else={
            <Text style={{ color: "#9c332b" }}>
              이 방의 대화를 삭제할까요? 되돌릴 수 없습니다.
            </Text>
          }
        >
          {name.field}
          <If when={invalid()}>
            <Text style={{ color: "#9c332b" }}>
              방 이름을 1~60자로 입력하세요.
            </Text>
          </If>
        </If>
        <View class="flex-row gap-2">
          {button("취소", () => op.set(""))}
          {button(
            op() === "rename" ? "이름 저장" : "대화 삭제",
            () => send(op()),
            true,
          )}
        </View>
      </If>
    </View>
  );
}
function Details(p: Props & { pack: Pack; close: () => void }) {
  const editing = signal(false);
  const a = () => p.pack;
  return (
    <If
      when={editing()}
      else={
        <View class="gap-4">
          <View class="flex-row items-center gap-2">
            {button("← 서재", p.close)}
            <View class="flex-1" />
            {button("편집", () => editing.set(true))}
            {button("새 대화방", () => p.send("newRoom", a().id), true)}
          </View>
          <View style={{ flexDirection: narrow() ? "column" : "row", gap: 24 }}>
            <View style={{ width: narrow() ? "100%" : 260 }}>
              <Cover pack={a()} height={narrow() ? 210 : 340} />
            </View>
            <View class="gap-3" style={{ flex: 1 }}>
              <Text style={{ fontSize: 27, color: ink, fontFamily: "serif" }}>
                {a().title}
              </Text>
              <Text style={{ color: blue }}>
                {[a().author, a().folder, ...a().tags.map((t) => "#" + t)]
                  .filter(Boolean)
                  .join("  ")}
              </Text>
              <Text style={{ fontSize: 15, lineHeight: 24, color: muted }}>
                {a().description}
              </Text>
              {button(
                a().rooms.length ? "최근 대화 이어가기" : "이야기 시작",
                () => p.send("open", a().id),
                true,
              )}
              <Text style={{ color: ink, fontSize: 18, marginTop: 12 }}>
                대화방 {a().rooms.length}
              </Text>
              <Each of={a().rooms} key={(r) => r.id}>
                {(r) => <RoomLine {...p} id={a().id} r={r()} />}
              </Each>
            </View>
          </View>
        </View>
      }
    >
      <Editor {...p} pack={a()} close={() => editing.set(false)} />
    </If>
  );
}
const query = signal("");
const filter = signal("");
export function Library(p: Props) {
  const detail = signal(""),
    search = input("이름, 만든 사람, 태그로 찾기", "", false, query);
  const packs = () => p.state().packs;
  const current = computed(() => packs().find((a) => a.id === detail()));
  const filters = computed(() => [
    ...new Set(
      packs().flatMap((a) => [
        ...(a.folder ? ["폴더 · " + a.folder] : []),
        ...a.tags.map((t) => "#" + t),
      ]),
    ),
  ]);
  const shown = computed(() =>
    packs().filter((a) => {
      const f = filter();
      return (
        (!f ||
          (f === "즐겨찾기"
            ? a.favorite
            : f.startsWith("#")
              ? a.tags.includes(f.slice(1))
              : a.folder === f.slice(5))) &&
        [a.title, a.author, a.description, a.folder, ...a.tags]
          .join(" ")
          .toLowerCase()
          .includes(search.text().trim().toLowerCase())
      );
    }),
  );
  const width = computed(() =>
    Math.min(windowSize().width - 2 * (narrow() ? 16 : 36), 1040),
  );
  const tile = computed(() => {
    const cols = width() < 460 ? 2 : width() < 780 ? 3 : 4;
    return Math.floor((width() - 16 * (cols - 1)) / cols);
  });
  const recent = computed(
    () =>
      packs()
        .filter((a) => a.rooms.length)
        .sort((a, b) => b.rooms[0].saved - a.rooms[0].saved)[0],
  );
  const order = ["recent", "title", "added"];
  const sort = () => order.indexOf(p.state().settings.sort);
  return (
    <Scroll
      class="flex-1"
      contentClass="items-center pb-10"
      keyboardShouldPersistTaps="handled"
    >
      <View style={{ width: width(), gap: 18, paddingTop: narrow() ? 16 : 30 }}>
        <If
          when={p.state().greetings !== null}
          else={
            <If
              when={current()}
              else={
                <View class="gap-4">
                  <View class="flex-row items-center gap-2">
                    <Text
                      style={{
                        flex: 1,
                        fontSize: narrow() ? 25 : 32,
                        fontFamily: "serif",
                        color: ink,
                      }}
                    >
                      서재
                    </Text>
                    {button(
                      () => (narrow() ? "백업" : "백업 · 데이터 이전"),
                      () => p.panel("backup"),
                    )}
                    {button("설정", () => p.panel("settings"))}
                  </View>
                  <If when={p.state().first}>
                    <View class="gap-3" style={{ paddingVertical: 12 }}>
                      <Text style={{ fontSize: 17, color: ink }}>
                        어떤 화면으로 시작할까요?
                      </Text>
                      <View class="flex-row gap-2">
                        {button("채팅", () => p.send("mode", "chat"))}
                        {button("소설", () => p.send("mode", "reader"))}
                        {button("시네마", () => p.send("mode", "visual_novel"))}
                      </View>
                    </View>
                  </If>
                  <If
                    when={
                      recent() &&
                      !filter() &&
                      !search.text().trim() &&
                      !p.state().first
                    }
                  >
                    <View
                      role="button"
                      accessibilityLabel="최근 대화 이어가기"
                      onPress={() =>
                        p.send("room", {
                          id: recent().id,
                          room: recent().rooms[0].id,
                        })
                      }
                      style={{
                        flexDirection: "row",
                        height: narrow() ? 104 : 148,
                        backgroundColor: "#172a3e",
                        borderRadius: 12,
                        overflow: "hidden",
                      }}
                    >
                      <View
                        style={{
                          flex: 1,
                          justifyContent: "center",
                          paddingHorizontal: narrow() ? 14 : 24,
                          gap: 7,
                        }}
                      >
                        <Text style={{ fontSize: 13, color: "#b6cee1" }}>
                          이어서 읽기　→
                        </Text>
                        <Text
                          class="truncate"
                          style={{
                            fontFamily: "serif",
                            color: "white",
                            fontSize: narrow() ? 19 : 26,
                          }}
                        >
                          {recent()?.title}
                        </Text>
                        <Text
                          class="truncate"
                          style={{ fontSize: 14, color: "#dae6f1" }}
                        >
                          {recent()?.rooms[0]?.name}
                        </Text>
                      </View>
                      <If when={recent()?.backdrop || recent()?.cover}>
                        <Image
                          src={recent()?.backdrop || recent()?.cover || ""}
                          style={{
                            width: narrow() ? "42%" : "58%",
                            height: "100%",
                            objectFit: "cover",
                          }}
                        />
                      </If>
                    </View>
                  </If>
                  <View class="flex-row gap-2 items-center">
                    <View class="flex-1">{search.field}</View>
                    {button("카드 가져오기", () => p.send("import"), true)}
                  </View>
                  <View
                    style={{
                      flexDirection: narrow() ? "column-reverse" : "row",
                      gap: 8,
                      alignItems: narrow() ? "flex-start" : "center",
                    }}
                  >
                    <Scroll
                      horizontal
                      scrollbar={false}
                      style={narrow() ? { width: "100%" } : { flex: 1 }}
                      contentClass="flex-row gap-2"
                    >
                      <Each of={["전체", "즐겨찾기", ...filters()]}>
                        {(v) =>
                          button(
                            v,
                            () => filter.set(v() === "전체" ? "" : v()),
                            () => (filter() || "전체") === v(),
                          )
                        }
                      </Each>
                    </Scroll>
                    {button(
                      () => ["최근 대화순", "이름순", "추가순"][sort()] + " ↓",
                      () => p.send("sort", order[(sort() + 1) % 3]),
                    )}
                  </View>
                  <If when={p.state().loading}>
                    <Text style={{ color: muted }}>불러오는 중…</Text>
                  </If>
                  <If when={!shown().length && !p.state().loading}>
                    <Text style={{ color: muted }}>
                      {packs().length
                        ? "검색 결과가 없어요."
                        : "카드를 가져와 첫 대화를 시작하세요."}
                    </Text>
                    {button("필터 지우기", () => {
                      filter.set("");
                      search.text.set("");
                    })}
                  </If>
                  <View class="flex-row flex-wrap" style={{ gap: 16 }}>
                    <Each of={shown()} key={(a) => a.id}>
                      {(a) => (
                        <View style={{ width: tile(), gap: 9 }}>
                          <View
                            role="button"
                            accessibilityLabel={a().title}
                            onPress={() => p.send("open", a().id)}
                          >
                            <Cover
                              pack={a()}
                              height={Math.round(tile() * 1.27)}
                            />
                          </View>
                          <View class="flex-row items-center gap-1">
                            <View
                              role="button"
                              class="flex-1"
                              onPress={() => p.send("open", a().id)}
                            >
                              <Text
                                style={{
                                  color: ink,
                                  fontSize: 17,
                                  fontWeight: 600,
                                }}
                              >
                                {a().title}
                              </Text>
                            </View>
                            <View
                              role="button"
                              accessibilityLabel={a().title + " 즐겨찾기"}
                              onPress={() => p.send("favorite", a().id)}
                              style={{ padding: 5 }}
                            >
                              <Text
                                style={{
                                  color: a().favorite ? "#b35327" : muted,
                                  fontSize: 21,
                                }}
                              >
                                {a().favorite ? "★" : "☆"}
                              </Text>
                            </View>
                          </View>
                          <View
                            role="button"
                            accessibilityLabel={a().title + " 상세"}
                            onPress={() => detail.set(a().id)}
                            style={{ paddingVertical: 6 }}
                          >
                            <Text style={{ fontSize: 14, color: blue }}>
                              {a().rooms.length
                                ? `대화방 ${a().rooms.length} · 상세 ›`
                                : "캐릭터 상세 ›"}
                            </Text>
                          </View>
                        </View>
                      )}
                    </Each>
                  </View>
                </View>
              }
            >
              <Details {...p} pack={current()!} close={() => detail.set("")} />
            </If>
          }
        >
          <Greeting {...p} />
        </If>
      </View>
    </Scroll>
  );
}
