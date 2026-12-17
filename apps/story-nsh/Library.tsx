import {
  Canvas,
  Image,
  Path2D,
  Scroll,
  Text,
  View,
  computed,
  signal,
  windowSize,
  type TextStyle,
} from "nsh";
import { Input } from "nsh/base";
import bookFont from './fonts/NotoSerifKR.woff2';
import type { Pack, Props, Room } from "./state";

const fg = "#222928",
  quiet = "#68716f",
  ink = "#1b2627",
  rule = "#dddeda",
  danger = "#9c332b",
  brass = "#9a5b2e",
  cream = "#f3ecdc",
  sans = "'Pretendard','Apple SD Gothic Neo','Noto Sans CJK KR',sans-serif",
  serif = bookFont,
  display = "Georgia,'Noto Serif CJK KR',serif",
  feel = {
    activeStyle: { opacity: 0.62 },
    hoverStyle: { opacity: 0.72 },
    focusVisibleStyle: {
      outlineWidth: 2,
      outlineColor: "#6599ae",
      outlineOffset: 2,
    },
  };
const cloths = [
  ["#46798f", "#152a46", "#0b1426"],
  ["#4f7a6a", "#17302b", "#0a1714"],
  ["#7d5a80", "#2f1d38", "#150d1a"],
  ["#8f6244", "#37221a", "#170e0b"],
  ["#5a6a86", "#202b3c", "#10161f"],
];
const glyphs = {
  search: "M17 17l4 4M19 11a8 8 0 1 1-16 0 8 8 0 1 1 16 0",
  plus: "M12 4v16M4 12h16",
  gear: "M4 6h4m4 0h8M4 12h10m4 0h2M4 18h3m4 0h9M8 6a2 2 0 1 1 4 0 2 2 0 1 1-4 0M14 12a2 2 0 1 1 4 0 2 2 0 1 1-4 0M7 18a2 2 0 1 1 4 0 2 2 0 1 1-4 0",
  next: "M9 5l7 7-7 7",
  right: "M4 12h16m-7-7 7 7-7 7",
};
type Glyph = keyof typeof glyphs;

const narrow = () => windowSize().width <= 565;
const em = () => {
  const w = windowSize().width;
  return w <= 565 ? 14 : Math.min(18, Math.max(12, Math.round(w * 0.185) / 10));
};
const pad = () => (narrow() ? 1.2 : 3.2) * em();
const inner = () => Math.min(windowSize().width, 1200) - 2 * pad();
const txt = (size: number, extra: Partial<TextStyle> = {}): TextStyle => ({
  fontFamily: sans,
  fontSize: size * em(),
  lineHeight: 1.58 * size * em(),
  letterSpacing: -0.018 * size * em(),
  color: fg,
  ...extra,
});
const serifTitle = (
  size: number,
  extra: Partial<TextStyle> = {},
): TextStyle => ({
  fontFamily: serif,
  fontWeight: 500,
  fontSize: size * em(),
  lineHeight: 1.36 * size * em(),
  letterSpacing: -0.045 * size * em(),
  color: fg,
  ...extra,
});
const prose = (size: number, extra: Partial<TextStyle> = {}): TextStyle => ({
  fontFamily: serif,
  fontSize: size * em(),
  lineHeight: 1.95 * size * em(),
  letterSpacing: -0.013 * size * em(),
  color: fg,
  ...extra,
});
const extent = (s: string) =>
  Array.from(s).reduce(
    (n, c) => n + (c === " " ? 0.3 : c.codePointAt(0)! > 0x2e7f ? 1 : 0.55),
    0,
  );
function fit(title: string, cuts: number[], scales: number[]) {
  return (
    scales[cuts.findIndex((cut) => extent(title) <= cut)] ??
    scales[scales.length - 1]
  );
}
function clothOf(a: Pack) {
  let h = 0;
  for (const c of a.id) h = (h * 31 + c.charCodeAt(0)) >>> 0;
  return cloths[h % cloths.length];
}
const meta = (a: Pack) =>
  [a.author, a.folder, ...a.tags.map((t) => "#" + t)]
    .filter(Boolean)
    .join("　·　");
const stacked = (title: string) => {
  const at = title.indexOf(" ");
  return at < 0 ? title : title.slice(0, at) + "\n" + title.slice(at + 1);
};

function Icon(p: { name: Glyph; size: number; color: string }) {
  return (
    <Canvas
      style={{ width: p.size, height: p.size }}
      draw={(cx, size) => {
        cx.scale(size.width / 24, size.height / 24);
        cx.lineWidth = 1.65;
        cx.lineCap = "round";
        cx.lineJoin = "round";
        cx.strokeStyle = p.color;
        cx.stroke(new Path2D(glyphs[p.name]));
      }}
    />
  );
}
function tool(name: Glyph, label: string, run: () => void) {
  return (
    <View
      role="button"
      accessibilityLabel={label}
      tooltip={label}
      onPress={run}
      {...feel}
      style={{
        minWidth: Math.max(2 * em(), 40),
        minHeight: Math.max(2.5 * em(), 44),
        alignItems: "center",
        justifyContent: "center",
      }}
    >
      <Icon name={name} size={1.27 * em()} color={fg} />
    </View>
  );
}
function action(
  label: string | (() => string),
  run: () => void,
  tone: "ink" | "quiet" | "danger" = "ink",
  arrow = false,
) {
  const title = () => (typeof label === "string" ? label : label());
  const color = () =>
    tone === "ink" ? ink : tone === "danger" ? danger : quiet;
  const firm = tone !== "quiet";
  return (
    <View
      role="button"
      accessibilityLabel={title()}
      onPress={run}
      {...feel}
      style={{
        flexDirection: "row",
        alignItems: "center",
        columnGap: 0.6 * em(),
        minHeight: 44,
        flexShrink: 0,
      }}
    >
      <Text
        style={txt(1, {
          color: color(),
          fontWeight: firm ? 600 : 400,
          lineHeight: 1.4 * em(),
          borderBottomWidth: firm ? 1 : 0,
          borderBottomColor: color(),
        })}
      >
        {title()}
      </Text>
      <If when={arrow}>
        <Icon name="right" size={1.1 * em()} color={color()} />
      </If>
    </View>
  );
}
function input(
  label: string,
  initial = "",
  multi = false,
  text = signal(initial),
  focus: () => boolean = () => false,
) {
  return {
    text,
    field: (
      <Input
        accessibilityLabel={label}
        placeholder={label}
        autoFocus={focus()}
        value={text()}
        onChange={(e) => text.set(e.value)}
        multiline={multi}
        style={{
          minWidth: 0,
          fontFamily: sans,
          fontSize: em(),
          lineHeight: 1.58 * em(),
          letterSpacing: -0.018 * em(),
          color: fg,
          placeholderColor: quiet,
          paddingTop: 0.45 * em(),
          paddingBottom: 0.45 * em(),
          paddingLeft: multi ? 0.9 * em() : 0,
          paddingRight: multi ? 0.9 * em() : 0,
          borderBottomWidth: 1,
          borderBottomColor: fg,
          ...(multi && {
            minHeight: 7 * em(),
            borderWidth: 1,
            borderColor: rule,
          }),
        }}
      />
    ),
  };
}
function Jacket(p: { a: () => Pack }) {
  const failed = signal("");
  const art = () => {
    const x = p.a();
    return x.cover || x.backdrop;
  };
  const title = () => p.a().title.trim() || "제목 없음";
  const latin = () =>
    /^[\w .,!?'"’·:;&\-()]+$/.test(title()) && /[A-Za-z]/.test(title());
  const size = () =>
    (narrow() ? (latin() ? 1.7 : 1.52) : latin() ? 2.35 : 2.1) *
    em() *
    fit(title(), [11, 20], [1, 0.76, 0.58]);
  return (
    <View
      style={{
        width: "100%",
        aspectRatio: 0.746,
        position: "relative",
        overflow: "hidden",
        backgroundColor: clothOf(p.a())[1],
        boxShadow: [{ x: 0, y: 4, blur: 9, color: "#17212d1f" }],
      }}
    >
      <If
        when={art() && failed() !== art()}
        else={<Cloth a={p.a} title={title} />}
      >
        <Image
          src={art()}
          onError={() => failed.set(art())}
          style={{
            position: "absolute",
            top: 0,
            left: 0,
            right: 0,
            bottom: 0,
            width: "100%",
            height: "100%",
            objectFit: "cover",
          }}
        />
        <View
          style={{
            position: "absolute",
            top: 0,
            left: 0,
            right: 0,
            bottom: 0,
            backgroundImage:
              "linear-gradient(0deg,#101825e0 0%,transparent 60%),linear-gradient(90deg,#0003,transparent 4%,#fff3 4.7%,transparent 6%)",
          }}
        />
        <Text
          style={{
            position: "absolute",
            bottom: "10%",
            left: "12%",
            right: "9%",
            numberOfLines: 3,
            textOverflow: "ellipsis",
            color: "#ffffff",
            fontFamily: latin() ? display : serif,
            fontStyle: latin() ? "italic" : "normal",
            fontWeight: 500,
            fontSize: size(),
            lineHeight: size() * 1.36,
            letterSpacing: latin() ? 0 : -0.045 * size(),
          }}
        >
          {stacked(title())}
        </Text>
      </If>
    </View>
  );
}
function Cloth(p: { a: () => Pack; title: () => string }) {
  const tones = () => clothOf(p.a());
  const size = () =>
    (narrow() ? 1.32 : 1.7) * em() * fit(p.title(), [12, 24], [1, 0.82, 0.66]);
  return (
    <View
      style={{
        position: "absolute",
        top: 0,
        left: 0,
        right: 0,
        bottom: 0,
        backgroundColor: tones()[2],
        backgroundImage: `radial-gradient(ellipse at 50% 100%, ${tones()[0]}, ${tones()[1]} 55%, ${tones()[2]})`,
        alignItems: "center",
        justifyContent: "center",
        paddingHorizontal: "11%",
      }}
    >
      <View
        style={{
          position: "absolute",
          top: "5.5%",
          bottom: "5.5%",
          left: "6.5%",
          right: "6.5%",
          borderWidth: 1,
          borderColor: "#f3ecdc4d",
        }}
      />
      <Text
        style={{
          numberOfLines: 4,
          textOverflow: "ellipsis",
          textAlign: "center",
          color: cream,
          fontFamily: serif,
          fontWeight: 500,
          fontSize: size(),
          lineHeight: size() * 1.5,
          letterSpacing: 0.06 * size(),
        }}
      >
        {stacked(p.title())}
      </Text>
      <View
        style={{
          width: 1.6 * em(),
          height: 1,
          backgroundColor: "#f3ecdc99",
          marginTop: 1.1 * em(),
        }}
      />
      <If when={p.a().author}>
        <Text
          style={{
            numberOfLines: 1,
            color: "#f3ecdcbb",
            fontFamily: sans,
            fontSize: 0.78 * em(),
            lineHeight: 1.5 * 0.78 * em(),
            letterSpacing: 0.12 * em(),
            marginTop: 0.6 * em(),
          }}
        >
          {p.a().author}
        </Text>
      </If>
    </View>
  );
}
function Book(p: Props & { a: () => Pack; detail: (id: string) => void }) {
  const a = p.a;
  const open = () => p.send("open", a().id);
  const caption = () => {
    const x = a(),
      room = x.rooms[0];
    return room
      ? [room.name, `대화방 ${x.rooms.length}`].join("　·　")
      : [x.author, x.folder, "아직 읽기 전"].filter(Boolean).join("　·　");
  };
  return (
    <View>
      <View
        role="button"
        accessibilityLabel={a().title}
        onPress={open}
        {...feel}
      >
        <Jacket a={a} />
      </View>
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          marginTop: 0.85 * em(),
        }}
      >
        <View
          role="button"
          onPress={open}
          {...feel}
          style={{ flex: 1, minWidth: 0, minHeight: 36 }}
        >
          <Text
            style={txt(narrow() ? 1 : 1.16, {
              fontWeight: 580,
              numberOfLines: 2,
            })}
          >
            {a().title}
          </Text>
        </View>
        <View
          role="button"
          testID={"card-favorite-" + a().id}
          accessibilityLabel={a().title + " 즐겨찾기"}
          hitSlop={8}
          onPress={() => p.send("favorite", a().id)}
          {...feel}
          style={{ paddingLeft: 6, paddingVertical: 4 }}
        >
          <Text
            style={{
              minWidth: 1.25 * em(),
              textAlign: "center",
              fontSize: 1.25 * em(),
              lineHeight: 1.25 * em(),
              color: a().favorite ? brass : quiet,
            }}
          >
            {a().favorite ? "★" : "☆"}
          </Text>
        </View>
      </View>
      <View
        role="button"
        testID={"card-details-" + a().id}
        accessibilityLabel={a().title + " 상세"}
        hitSlop={4}
        onPress={() => p.detail(a().id)}
        {...feel}
        style={{
          flexDirection: "row",
          alignItems: "center",
          columnGap: 0.35 * em(),
          marginTop: 0.2 * em(),
          paddingVertical: 4,
          minHeight: 30,
        }}
      >
        <Text
          style={txt(narrow() ? 0.82 : 0.93, {
            color: quiet,
            flex: 1,
            minWidth: 0,
            numberOfLines: 2,
          })}
        >
          {caption()}
        </Text>
        <Icon name="next" size={0.85 * em()} color={quiet} />
      </View>
    </View>
  );
}
function Spread(p: Props & { a: () => Pack; detail: (id: string) => void }) {
  const a = p.a;
  const open = () => p.send("open", a().id);
  const room = () => a().rooms[0];
  return (
    <View
      style={{
        flexDirection: "row",
        alignItems: "stretch",
        columnGap: 2.4 * em(),
      }}
    >
      <View
        role="button"
        accessibilityLabel={a().title}
        onPress={open}
        {...feel}
        style={{ width: Math.min(inner() * 0.42, 400), flexShrink: 0 }}
      >
        <Jacket a={a} />
      </View>
      <View
        style={{
          flex: 1,
          minWidth: 0,
          maxWidth: 38 * em(),
          gap: 0.8 * em(),
          paddingTop: 0.3 * em(),
        }}
      >
        <Text
          style={serifTitle(1.98, {
            fontWeight: 550,
            lineHeight: 1.3 * 1.98 * em(),
            numberOfLines: 3,
          })}
        >
          {a().title}
        </Text>
        <If when={meta(a())}>
          <Text style={txt(0.94, { color: quiet, numberOfLines: 2 })}>
            {meta(a())}
          </Text>
        </If>
        <Text style={prose(1.1, { numberOfLines: 8 })}>{a().description}</Text>
        <If when={room()}>
          <View style={{ height: 0.4 * em() }} />
          <Text style={txt(0.87, { color: quiet })}>
            대화방 {a().rooms.length}
          </Text>
          <Text style={txt(1.11, { fontWeight: 580, numberOfLines: 1 })}>
            {room()!.name}
          </Text>
          <Text style={txt(0.87, { color: quiet, numberOfLines: 1 })}>
            {relativeTime(room()!.saved)}
          </Text>
        </If>
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            flexWrap: "wrap",
            columnGap: 1.5 * em(),
          }}
        >
          {action(
            () => (room() ? "이어서 읽기" : "이야기 시작"),
            open,
            "ink",
            true,
          )}
          {action("상세 보기", () => p.detail(a().id), "quiet")}
        </View>
      </View>
    </View>
  );
}
function Greeting(p: Props) {
  const name = input("대화방 이름");
  const start = (index: number) =>
    p.send("greeting", { name: name.text(), index });
  const row = (label: () => string, run: () => void, last = false) => (
    <View
      role="button"
      accessibilityLabel={label()}
      onPress={run}
      {...feel}
      style={{
        borderTopWidth: 1,
        borderTopColor: rule,
        paddingVertical: 1.22 * em(),
      }}
    >
      <Text
        style={txt(1.11, {
          fontWeight: last ? 400 : 550,
          lineHeight: 1.55 * 1.11 * em(),
          letterSpacing: -0.032 * 1.11 * em(),
          color: last ? quiet : fg,
          numberOfLines: 3,
        })}
      >
        {label()}
      </Text>
    </View>
  );
  return (
    <View style={{ paddingBottom: 2 * em() }}>
      <View
        style={{
          height: (narrow() ? 4.5 : 5.5) * em(),
          justifyContent: "center",
        }}
      >
        <Text
          role="header"
          accessibilityLevel={1}
          style={serifTitle(2, { lineHeight: 1.3 * 2 * em() })}
        >
          {p.state().newRoom ? "새 대화방" : "첫 장면 선택"}
        </Text>
      </View>
      <If when={p.state().newRoom}>
        <Text style={txt(0.92, { color: quiet })}>대화방 이름</Text>
        <View style={{ marginBottom: 0.8 * em() }}>{name.field}</View>
      </If>
      <Text style={txt(0.94, { color: quiet, marginBottom: 0.6 * em() })}>
        어느 장면에서 시작할까요?
      </Text>
      {row(
        () => "기본 장면으로 시작",
        () => start(0),
      )}
      <Each of={p.state().greetings ?? []}>
        {(g, i) => row(g, () => start(i() + 1))}
      </Each>
      {row(
        () => "취소",
        () => start(-1),
        true,
      )}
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
    <View style={{ gap: 1.1 * em(), paddingBottom: 2 * em() }}>
      <View
        style={{
          height: (narrow() ? 4.5 : 5.5) * em(),
          justifyContent: "center",
        }}
      >
        <Text
          role="header"
          accessibilityLevel={1}
          style={serifTitle(2, { lineHeight: 1.3 * 2 * em() })}
        >
          캐릭터 편집
        </Text>
      </View>
      <If when={error()}>
        <Text style={txt(0.94, { color: danger })}>{error()}</Text>
      </If>
      <Each of={Object.values(fields)}>
        {(f, i) => (
          <View>
            <Text style={txt(0.92, { color: quiet, marginBottom: 0.2 * em() })}>
              {["이름", "만든 사람", "폴더", "태그 · 쉼표로 구분", "설명"][i()]}
            </Text>
            {f().field}
          </View>
        )}
      </Each>
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          columnGap: 1.5 * em(),
          marginTop: 0.6 * em(),
        }}
      >
        {action("취소", p.close, "quiet")}
        {action("변경 저장", () => {
          if (error()) return;
          p.send("editPack", {
            id: a.id,
            ...Object.fromEntries(
              Object.entries(fields).map(([k, v]) => [k, v.text()]),
            ),
          });
          p.close();
        })}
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
      style={{
        borderTopWidth: 1,
        borderTopColor: rule,
        paddingVertical: 0.4 * em(),
        gap: 0.9 * em(),
      }}
    >
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          columnGap: 1.2 * em(),
        }}
      >
        <View
          role="button"
          onPress={() => send("room")}
          {...feel}
          style={{ flex: 1, minWidth: 100, gap: 2, paddingVertical: 8 }}
        >
          <Text style={txt(1.03, { fontWeight: 560, numberOfLines: 2 })}>
            {p.r.name}
          </Text>
          <If
            when={[relativeTime(p.r.saved), p.r.scene]
              .filter(Boolean)
              .join(" · ")}
          >
            <Text style={txt(0.88, { color: quiet, numberOfLines: 1 })}>
              {[relativeTime(p.r.saved), p.r.scene].filter(Boolean).join(" · ")}
            </Text>
          </If>
        </View>
        <If when={!p.r.default && !op()}>
          {action(
            "이름 변경",
            () => {
              name.text.set(p.r.name);
              op.set("rename");
            },
            "quiet",
          )}
          {action("삭제", () => op.set("deleteRoom"), "quiet")}
        </If>
      </View>
      <If when={op()}>
        <View style={{ gap: 0.7 * em() }}>
          <If
            when={op() === "rename"}
            else={
              <Text style={txt(0.94, { color: danger })}>
                이 방의 대화를 삭제할까요? 되돌릴 수 없습니다.
              </Text>
            }
          >
            <Text style={txt(0.92, { color: quiet })}>새 방 이름</Text>
            {name.field}
            <If when={invalid()}>
              <Text style={txt(0.94, { color: danger })}>
                방 이름을 1~60자로 입력하세요.
              </Text>
            </If>
          </If>
          <View
            style={{
              flexDirection: "row",
              alignItems: "center",
              columnGap: 1.5 * em(),
              marginTop: 0.3 * em(),
            }}
          >
            {action("취소", () => op.set(""), "quiet")}
            {action(
              () => (op() === "rename" ? "이름 저장" : "대화 삭제"),
              () => send(op()),
              op() === "rename" ? "ink" : "danger",
            )}
          </View>
        </View>
      </If>
    </View>
  );
}
function Details(p: Props & { pack: () => Pack; close: () => void }) {
  const editing = signal(false);
  const a = p.pack;
  const open = () => p.send("open", a().id);
  const aside = () => (narrow() ? "40%" : Math.min(inner() * 0.36, 360));
  return (
    <If
      when={!editing()}
      else={<Editor {...p} pack={a()} close={() => editing.set(false)} />}
    >
      <View
        style={{ gap: 1.6 * em(), paddingTop: (narrow() ? 0.6 : 1.4) * em() }}
      >
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            columnGap: 1.2 * em(),
          }}
        >
          {action("← 서재", p.close, "quiet")}
          <View style={{ flex: 1 }} />
          {action("편집", () => editing.set(true), "quiet")}
          {action("새 대화방", () => p.send("newRoom", a().id))}
        </View>
        <View
          style={{
            flexDirection: "row",
            alignItems: "flex-start",
            columnGap: (narrow() ? 1.2 : 2.4) * em(),
          }}
        >
          <View
            role="button"
            accessibilityLabel={a().title}
            onPress={open}
            {...feel}
            style={{ width: aside(), flexShrink: 0 }}
          >
            <Jacket a={a} />
          </View>
          <View style={{ flex: 1, minWidth: 0, gap: 0.7 * em() }}>
            <Text
              style={serifTitle(narrow() ? 1.5 : 1.98, {
                fontWeight: 550,
                lineHeight: 1.3 * (narrow() ? 1.5 : 1.98) * em(),
                numberOfLines: 3,
              })}
            >
              {a().title}
            </Text>
            <If when={meta(a())}>
              <Text style={txt(0.94, { color: quiet, numberOfLines: 2 })}>
                {meta(a())}
              </Text>
            </If>
            <Text style={prose(1.1, { numberOfLines: narrow() ? 7 : 12 })}>
              {a().description}
            </Text>
          </View>
        </View>
        {action(
          () => (a().rooms.length ? "최근 대화 이어가기" : "이야기 시작"),
          open,
          "ink",
          true,
        )}
        <View style={{ borderTopWidth: 1, borderTopColor: "#cbcec6" }}>
          <Text
            style={txt(1.07, { fontWeight: 530, paddingVertical: 0.9 * em() })}
          >
            대화방 {a().rooms.length}
          </Text>
          <Each of={a().rooms} key={(r) => r.id}>
            {(r) => <RoomLine {...p} id={a().id} r={r()} />}
          </Each>
        </View>
      </View>
    </If>
  );
}

const query = signal("");
const filter = signal("");
const searchOpen = signal(false);
export function Library(p: Props) {
  const detail = signal(""),
    focusSearch = signal(false),
    search = input("작품이나 인물 찾기", "", false, query, focusSearch);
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
          .includes(query().trim().toLowerCase())
      );
    }),
  );
  const recent = computed(
    () =>
      packs()
        .filter((a) => a.rooms.length)
        .sort((a, b) => b.rooms[0].saved - a.rooms[0].saved)[0],
  );
  const only = computed(() => (packs().length === 1 ? shown()[0] : undefined));
  const spread = computed(() => !!only() && windowSize().width >= 700);
  const browsing = () => !filter() && !query().trim();
  const order = ["recent", "title", "added"],
    labels = ["최근 읽은 순", "제목순", "최근 추가순"];
  const sort = () => Math.max(0, order.indexOf(p.state().settings.sort));
  const toggleSearch = () => {
    searchOpen.set(!searchOpen());
    if (!searchOpen()) query.set("");
    focusSearch.set(searchOpen());
  };
  const clear = () => {
    filter.set("");
    query.set("");
  };
  const tab = (v: () => string) => {
    const on = () => (filter() || "전체") === v();
    return (
      <View
        role="button"
        accessibilityLabel={v()}
        accessibilityState={{ selected: on() }}
        hitSlop={4}
        onPress={() => filter.set(v() === "전체" ? "" : v())}
        {...feel}
        style={{
          flexShrink: 0,
          paddingTop: 10,
          paddingBottom: 9,
          borderBottomWidth: 1,
          borderBottomColor: on() ? ink : "transparent",
        }}
      >
        <Text
          style={txt(0.94, {
            color: on() ? ink : quiet,
            lineHeight: 1.4 * 0.94 * em(),
          })}
        >
          {v()}
        </Text>
      </View>
    );
  };
  return (
    <Scroll
      class="flex-1"
      contentClass="items-center"
      keyboardShouldPersistTaps="handled"
    >
      <View
        style={{
          width: Math.min(windowSize().width, 1200),
          paddingHorizontal: pad(),
          paddingBottom: 4 * em(),
        }}
      >
        <If when={p.state().greetings === null} else={<Greeting {...p} />}>
          <If
            when={!current()}
            else={
              <Details
                {...p}
                pack={() => current()!}
                close={() => detail.set("")}
              />
            }
          >
            <View
              style={{
                height: (narrow() ? 4.5 : 5.5) * em(),
                flexDirection: "row",
                alignItems: "center",
                justifyContent: "space-between",
              }}
            >
              <Text
                role="header"
                accessibilityLevel={1}
                style={serifTitle(2, { lineHeight: 1.3 * 2 * em() })}
              >
                서재
              </Text>
              <View
                style={{
                  flexDirection: "row",
                  alignItems: "center",
                  columnGap: 0.7 * em(),
                }}
              >
                {tool("search", "검색", toggleSearch)}
                {tool("plus", "가져오기", () => p.send("import"))}
                {tool("gear", "설정", () => p.panel("settings"))}
              </View>
            </View>
            <If when={searchOpen() || query().trim()}>
              <View style={{ marginBottom: em() }}>{search.field}</View>
            </If>
            <View
              style={{
                flexDirection: "row",
                alignItems: "center",
                borderTopWidth: 1,
                borderTopColor: "#cbcec6",
                borderBottomWidth: 1,
                borderBottomColor: "#dcded8",
                paddingVertical: 0.6 * em(),
                marginBottom: 1.5 * em(),
              }}
            >
              <Scroll
                horizontal
                scrollbar={false}
                style={{ flex: 1, minWidth: 0 }}
                contentStyle={{
                  flexDirection: "row",
                  alignItems: "center",
                  columnGap: 1.5 * em(),
                }}
              >
                <Each of={["전체", "즐겨찾기", ...filters()]}>
                  {(v) => tab(v)}
                </Each>
              </Scroll>
              <View
                role="button"
                accessibilityLabel={"정렬 · " + labels[sort()]}
                hitSlop={4}
                onPress={() => p.send("sort", order[(sort() + 1) % 3])}
                {...feel}
                style={{
                  flexShrink: 0,
                  marginLeft: 1.5 * em(),
                  paddingVertical: 10,
                }}
              >
                <Text
                  style={txt(0.94, {
                    color: quiet,
                    lineHeight: 1.4 * 0.94 * em(),
                  })}
                >
                  {labels[sort()]}　↓
                </Text>
              </View>
            </View>
            <If when={recent() && !spread() && browsing()}>
              <View
                role="button"
                accessibilityLabel="최근 대화 이어가기"
                hitSlop={10}
                onPress={() =>
                  p.send("room", {
                    id: recent()!.id,
                    room: recent()!.rooms[0].id,
                  })
                }
                {...feel}
                style={{
                  flexDirection: "row",
                  alignItems: "center",
                  columnGap: 0.8 * em(),
                  marginBottom: 1.5 * em(),
                }}
              >
                <Text style={txt(0.94, { color: quiet, flexShrink: 0 })}>
                  이어서 읽기
                </Text>
                <Text
                  style={txt(1, {
                    color: ink,
                    fontWeight: 580,
                    flex: 1,
                    minWidth: 0,
                    numberOfLines: 1,
                  })}
                >
                  {recent()!.title}　·　{recent()!.rooms[0].name}
                </Text>
                <Icon name="right" size={1.1 * em()} color={ink} />
              </View>
            </If>
            <If when={p.state().loading}>
              <Text style={txt(1, { color: quiet })}>불러오는 중…</Text>
            </If>
            <If when={!shown().length && !p.state().loading}>
              <View
                style={{
                  paddingVertical: 5 * em(),
                  alignItems: "center",
                  rowGap: 0.6 * em(),
                }}
              >
                <Text
                  style={txt(1.11, { fontWeight: 550, textAlign: "center" })}
                >
                  {packs().length
                    ? "검색 결과가 없어요."
                    : "카드를 가져와 첫 대화를 시작하세요."}
                </Text>
                {packs().length
                  ? action("필터 지우기", clear)
                  : action("카드 가져오기", () => p.send("import"))}
              </View>
            </If>
            <If when={spread()}>
              {() => <Spread {...p} a={() => only()!} detail={detail.set} />}
            </If>
            <If when={shown().length && !spread()}>
              <View
                style={{
                  display: "grid",
                  gridTemplateColumns: `repeat(${narrow() ? 2 : 3}, minmax(0, 1fr))`,
                  columnGap: (narrow() ? 1.1 : 2.4) * em(),
                  rowGap: (narrow() ? 1.8 : 2.4) * em(),
                }}
              >
                <Each of={shown()} key={(a) => a.id}>
                  {(a) => <Book {...p} a={a} detail={detail.set} />}
                </Each>
              </View>
            </If>
            <View
              style={{
                marginTop: 3 * em(),
                borderTopWidth: 1,
                borderTopColor: rule,
                paddingTop: 0.4 * em(),
                flexDirection: "row",
                alignItems: "center",
                justifyContent: "space-between",
              }}
            >
              {action("백업 · 데이터 이전", () => p.panel("backup"), "quiet")}
              <Text style={txt(0.87, { color: quiet })}>
                {packs().length}권
              </Text>
            </View>
          </If>
        </If>
      </View>
    </Scroll>
  );
}
