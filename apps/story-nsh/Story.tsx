import {
  computed,
  effect,
  Image,
  Keyboard,
  keyboardFrame,
  List,
  reduceMotion,
  safeArea,
  Scroll,
  signal,
  Storage,
  Text,
  token,
  untracked,
  View,
  windowSize,
  type InputRef,
  type ListRef,
  type ScrollEvent,
} from "nsh";
import { Button, Input } from "nsh/base";
import type { Mode, Props, Story } from "./state";
import { tablet } from "./tablet";
import { CinemaStage } from "./StoryCinema";
import {
  bookFont,
  CompactGhostButton,
  formatRisk,
  getTypography,
  NarrationRow,
} from "./StoryShared";
import { ConversationSidebar } from "./StorySidebar";

const modes = [
  { id: "chat", name: "채팅" },
  { id: "reader", name: "소설" },
  { id: "visual_novel", name: "시네마" },
] as const;

function Actions(p: {
  story: Story;
  mode: Mode;
  folded: boolean;
  toggle: () => void;
  refresh: () => void;
  choose: (id: string) => void;
}) {
  return (
    <If when={!p.story.busy && p.story.choices.length > 0}>
      <View class="w-full">
        <View
          class="flex-row items-center"
          classList={{ "border-b border-border": !p.folded }}
          style={{ minHeight: tablet() ? 80 : 56 }}
        >
          <Text
            class="flex-1 font-medium text-foreground"
            style={{ fontSize: tablet() ? 21 : 16 }}
          >
            {p.mode === "chat" ? "추천 답장" : "다음 행동"}
          </Text>
          <If when={!p.folded}>
            <CompactGhostButton label="다시 생성" onPress={p.refresh} />
          </If>
          <CompactGhostButton
            label={p.folded ? "펼치기" : "접기"}
            expanded={!p.folded}
            onPress={p.toggle}
          />
        </View>
        <If when={!p.folded}>
          <Each of={p.story.choices} key={(c) => c.id}>
            {(choice) => (
              <Button
                onPress={() => p.choose(choice().id)}
                class="items-start w-full border-b border-border hover:bg-muted"
                style={{
                  paddingVertical: tablet() ? 30 : 16,
                  gap: tablet() ? 12 : 6,
                  transitionDuration: 0,
                }}
              >
                <Text
                  class="font-medium text-foreground"
                  style={{
                    fontSize: tablet() ? 23 : 17,
                    lineHeight: tablet() ? 35 : 26,
                  }}
                >
                  {choice().label}
                </Text>
                <If when={choice().hint.trim()}>
                  <Text
                    class="text-muted-foreground"
                    style={{
                      fontSize: tablet() ? 19 : 14,
                      lineHeight: tablet() ? 31 : 23,
                    }}
                  >
                    {choice().hint}
                  </Text>
                </If>
                <If when={formatRisk(choice().risk)}>
                  {(risk) => (
                    <Text
                      class="text-warning"
                      style={{ fontSize: tablet() ? 16 : 13 }}
                    >
                      {risk().label}
                    </Text>
                  )}
                </If>
              </Button>
            )}
          </Each>
        </If>
      </View>
    </If>
  );
}

function Bookmark(p: {
  story: Story;
  page: number;
  go: (index: number) => void;
}) {
  const key = computed(() => `reader:${p.story.room}`);
  const saved = signal<{ key: string; id: string | null } | null>(null),
    failed = signal(false);
  const index = computed(() =>
    saved()?.key === key() && saved()?.id !== null
      ? p.story.history.findIndex((b) => b.id === saved()?.id)
      : -1,
  );
  effect(() => {
    const k = key();
    Storage.getItem(k)
      .then((id) => {
        if (k === key()) saved.set({ key: k, id });
      })
      .catch(() => failed.set(true));
  });
  const press = async () => {
    const k = key(),
      i = index();
    if (i >= 0 && p.page !== i) {
      p.go(i);
      return;
    }
    const block = p.story.history[p.page];
    if (!block) return;
    const id = i < 0 ? block.id : null;
    try {
      if (id === null) await Storage.removeItem(k);
      else await Storage.setItem(k, id);
      if (k === key()) {
        saved.set({ key: k, id });
        failed.set(false);
      }
    } catch {
      failed.set(true);
    }
  };
  return (
    <CompactGhostButton
      disabled={!failed() && saved()?.key !== key()}
      label={
        failed()
          ? "저장 오류"
          : index() < 0
            ? "책갈피"
            : index() === p.page
              ? "책갈피 해제"
              : `책갈피 ${index() + 1}`
      }
      onPress={press}
    />
  );
}

export function StoryScreen(p: Props) {
  let list: ListRef | undefined, input: InputRef | undefined;
  let anchor: { index: number; offset: number } | null = null,
    switchId = 0,
    restoredRoom = "";
  const story = computed(() => p.state().story);
  const layout = computed(() => p.state().layout),
    mode = computed(() => layout().mode);
  const cinema = () => mode() === "visual_novel",
    reader = () => mode() === "reader",
    chat = () => mode() === "chat";
  const wide = () => windowSize().width >= 760;
  const split = () =>
    cinema() &&
    windowSize().width >= 900 &&
    windowSize().width > windowSize().height;
  const plate = () => reader() && wide() && !!story()?.background;
  const following = signal((untracked(story)?.history.length ?? 0) > 1),
    drawer = signal(false),
    hidden = signal(false);
  const expanded = signal(false),
    folded = signal(false),
    page = signal((untracked(story)?.history.length || 1) - 1);
  const inset = () =>
    p.state().settings.hardware_keyboard ? 0 : keyboardFrame().height;
  const stageHeight = () =>
    Math.max(
      375,
      windowSize().height -
        safeArea().top -
        safeArea().bottom -
        inset() -
        (split() ? 0 : Math.min(360, windowSize().height * 0.38)),
    );
  const width = () => (reader() ? 790 : 860);
  const typography = computed(() => getTypography(layout()));
  const restore = () => {
    const s = untracked(story);
    if (!s?.history.length || restoredRoom === s.room) return;
    restoredRoom = s.room;
    anchor = null;
    page.set(s.history.length - 1);
    if (!untracked(cinema) && s.history.length > 1)
      list?.scrollToEnd({ animated: false });
  };
  const last = computed(() => {
    const s = story();
    return `${s?.room}:${s?.history.at(-1)?.id}:${s?.turn}`;
  });
  effect(() => {
    last();
    if (untracked(cinema))
      queueMicrotask(() => {
        if (untracked(cinema)) list?.scrollTo({ y: 0, animated: false });
      });
    if (untracked(following))
      page.set((untracked(story)?.history.length || 1) - 1);
  });
  effect(() => {
    if (wide() || !chat()) drawer.set(false);
  });
  const switchMode = async (next: Mode) => {
    const s = untracked(story),
      id = ++switchId;
    if (!s || next === untracked(mode)) return;
    const pos = untracked(cinema)
      ? anchor
      : untracked(following)
        ? null
        : ((await list?.measureScrollPosition()) ?? null);
    if (id !== switchId || s.room !== untracked(story)?.room) return;
    anchor = pos;
    expanded.set(false);
    folded.set(false);
    p.send("mode", next);
    queueMicrotask(() => {
      if (id !== switchId || untracked(mode) !== next) return;
      if (next === "visual_novel") list?.scrollTo({ y: 0, animated: false });
      else if (pos && pos.index < s.history.length)
        list?.scrollToIndex({
          index: pos.index,
          viewOffset: -pos.offset,
          animated: false,
        });
      else if (s.history.length > 1) list?.scrollToEnd({ animated: false });
    });
  };
  const scroll = (e: ScrollEvent) => {
    if (untracked(cinema)) return;
    const end = e.offset.y + 24 >= e.contentSize.height - e.size.height;
    if (end !== untracked(following)) following.set(end);
    if (untracked(reader)) {
      if (end) page.set((untracked(story)?.history.length || 1) - 1);
      else
        list?.measureScrollPosition().then((pos) => {
          if (pos && untracked(reader) && !untracked(following))
            page.set(pos.index);
        });
    }
  };
  const bottom = (animate = false) => {
    anchor = null;
    following.set(true);
    if (!cinema()) list?.scrollToEnd({ animated: animate && !reduceMotion() });
  };
  const navigate = (index: number) => {
    page.set(index);
    list?.scrollToIndex({ index, animated: !reduceMotion() });
  };
  const canSend = () => !story()?.busy && !!p.draft().trim();
  const submit = () => {
    input?.commitComposition();
    if (!canSend()) return;
    Keyboard.dismiss();
    bottom();
    p.send("submit", p.draft().trim());
    p.setDraft("");
    expanded.set(false);
  };
  const choose = (id: string) => {
    if (!story()?.edit) {
      bottom();
      expanded.set(false);
    }
    p.send("choice", id);
  };
  const media = (id: string, paragraph: number) =>
    p.send("media", { id, paragraph });
  const menu = () => p.panel("menu"),
    settings = () => p.panel("appearance"),
    back = () => p.send("back");
  const composer = () =>
    story()?.play !== "novel" ||
    story()?.edit ||
    !story()?.choices.length ||
    !!p.draft();
  const actions = (s: () => Story) => (
    <Actions
      story={s()}
      mode={mode()}
      folded={chat() ? !expanded() : folded()}
      toggle={() =>
        chat() ? expanded.update((x) => !x) : folded.update((x) => !x)
      }
      refresh={() => p.send("refreshChoices")}
      choose={choose}
    />
  );
  const sidebar = (s: () => Story, compact: boolean) => (
    <ConversationSidebar
      packs={p.state().packs}
      story={s()}
      hasDraft={!!p.draft().trim()}
      compactDrawer={compact}
      onCloseDrawer={() => drawer.set(false)}
      onSelectPack={(id) => p.send("open", id)}
      onSelectRoom={(id, room) => p.send("room", { id, room })}
    />
  );
  const editor = () => (
    <If when={composer()}>
      <View
        class="w-full border-t border-input flex-row items-center gap-3"
        style={{ paddingVertical: tablet() ? 14 : 6 }}
      >
        <Input
          ref={input}
          value={p.draft()}
          onChange={(e) => p.setDraft(e.value)}
          onSubmit={submit}
          placeholder={
            chat() && story()?.speaker
              ? `${story()?.speaker}에게 답장`
              : "직접 입력"
          }
          returnKeyType="send"
          submitBehavior="submit"
          accessibilityLabel="이야기 입력"
          class="min-w-0 flex-1 text-foreground"
          style={{
            minHeight: 46,
            fontSize: tablet() ? 19 : 16,
            placeholderColor: token("muted-foreground"),
          }}
        />
        <Button
          disabled={!canSend()}
          onPress={submit}
          class="justify-center min-h-[46px] px-2 disabled:opacity-60"
        >
          <Text
            class="text-primary font-medium"
            style={{ fontSize: tablet() ? 18 : 15 }}
          >
            보내기
          </Text>
        </Button>
      </View>
    </If>
  );
  return (
    <If when={story()}>
      {(s) => (
        <View
          class="flex-1 bg-background flex-row"
          style={{ paddingBottom: inset() }}
        >
          <If when={chat() && wide() && !hidden()}>{sidebar(s, false)}</If>
          <If
            when={drawer()}
            else={
              <View class="flex-1 min-w-0">
                <If when={!cinema()}>
                  <View
                    class="flex-row items-center"
                    classList={{ "border-b border-border": chat() }}
                    style={{
                      paddingHorizontal: wide() ? 24 : 4,
                      minHeight: tablet() ? 76 : 54,
                    }}
                  >
                    <Button
                      onPress={back}
                      accessibilityLabel="← 뒤로"
                      class="min-h-[44px] min-w-[36px] items-center justify-center"
                    >
                      <Text class="text-foreground text-2xl">‹</Text>
                    </Button>
                    <If when={chat()}>
                      <Button
                        accessibilityLabel="대화 목록"
                        onPress={() =>
                          wide() ? hidden.update((x) => !x) : drawer.set(true)
                        }
                        class="min-h-[44px] min-w-[36px] justify-center items-center"
                      >
                        <Text class="text-foreground text-lg">≡</Text>
                      </Button>
                    </If>
                    <Text
                      class="flex-1 line-clamp-1 text-foreground font-medium"
                      style={{
                        fontSize: tablet() ? 21 : 16,
                        fontFamily: reader() ? bookFont : "sans-serif",
                      }}
                    >
                      {chat() ? s().speaker || s().title : s().title}
                    </Text>
                    <Each
                      of={modes.filter((m) => m.id !== mode())}
                      key={(m) => m.id}
                    >
                      {(m) => (
                        <CompactGhostButton
                          label={m().name}
                          onPress={() => switchMode(m().id)}
                        />
                      )}
                    </Each>
                    <If when={reader() && wide()}>
                      <Bookmark story={s()} page={page()} go={navigate} />
                    </If>
                    <Button
                      accessibilityLabel="화면 설정"
                      onPress={settings}
                      class="px-2 min-h-[44px] justify-center"
                    >
                      <View class="flex-row items-baseline">
                        <Text class="text-foreground text-lg">가</Text>
                        <Text class="text-foreground text-xs">가</Text>
                      </View>
                    </Button>
                    <Button
                      accessibilityLabel="이야기 메뉴"
                      onPress={menu}
                      class="px-2 min-h-[44px] justify-center"
                    >
                      <Text class="text-foreground text-xl">⋯</Text>
                    </Button>
                  </View>
                </If>
                <View class="flex-row flex-1 min-h-0">
                  <If when={plate()}>
                    <View
                      class="overflow-hidden ml-8 mb-7 mr-4"
                      style={{ width: "35%" }}
                    >
                      <Image
                        src={s().background}
                        accessibilityLabel={s().location}
                        style={{
                          width: "100%",
                          height: "100%",
                          objectFit: "cover",
                          objectPosition: "37% 55%",
                        }}
                      />
                      <View
                        class="absolute bottom-0 left-0 right-0 justify-end p-7"
                        style={{
                          height: "42%",
                          backgroundImage:
                            "linear-gradient(to bottom, transparent, #07111ec9)",
                        }}
                      >
                        <Text
                          style={{
                            fontFamily: bookFont,
                            fontSize: 29,
                            color: "#ffffff",
                          }}
                        >
                          {s().title}
                        </Text>
                      </View>
                    </View>
                  </If>
                  <View class="flex-1 min-w-0">
                    <List
                      ref={list}
                      each={cinema() ? [] : s().history}
                      keyExtractor={(b) => b.id || "opening"}
                      estimatedItemSize={300}
                      initialScrollAtEnd={!cinema() && s().history.length > 1}
                      maintainVisibleContentPosition={
                        cinema()
                          ? undefined
                          : { autoscrollToBottomThreshold: 24, animated: false }
                      }
                      scrollEventThrottle={48}
                      onContentSizeChange={restore}
                      testID="reading-scroll"
                      class="flex-1 min-h-0"
                      keyboardDismissMode="on-drag"
                      keyboardShouldPersistTaps="handled"
                      onScroll={scroll}
                      header={() => (
                        <View class="w-full">
                          <If when={cinema()}>
                            <CinemaStage
                              story={s()}
                              layout={layout()}
                              onToggleMedia={media}
                              height={stageHeight()}
                              onBack={back}
                              onMenu={menu}
                              onSettings={settings}
                              onMode={switchMode}
                            />
                          </If>
                          <If when={reader()}>
                            <View
                              class="w-full self-center gap-3"
                              style={{
                                maxWidth: width(),
                                paddingHorizontal: wide() ? 36 : 20,
                                paddingTop: 16,
                              }}
                            >
                              <If when={!plate() && !!s().background}>
                                <Image
                                  src={s().background}
                                  style={{
                                    width: "100%",
                                    height: 148,
                                    objectFit: "cover",
                                  }}
                                />
                              </If>
                              <Text
                                class="text-muted-foreground"
                                style={{ fontSize: tablet() ? 16 : 13 }}
                              >{`${s().turn}턴`}</Text>
                              <Text
                                class="text-foreground"
                                style={{
                                  fontFamily: bookFont,
                                  fontSize: tablet() ? 36 : 27,
                                }}
                              >
                                {s().location || s().title}
                              </Text>
                            </View>
                          </If>
                        </View>
                      )}
                      footer={() => (
                        <View
                          class="self-center w-full gap-3"
                          style={{
                            maxWidth: width(),
                            paddingHorizontal: wide() ? 36 : 20,
                            paddingVertical: split() ? 0 : 20,
                          }}
                        >
                          <If when={s().preview}>
                            <Text class="text-foreground" style={typography()}>
                              {s().preview}
                            </Text>
                          </If>
                          <If when={s().busy}>
                            <View class="flex-row justify-between items-center">
                              <Text class="text-muted-foreground">
                                생성 중…
                              </Text>
                              <CompactGhostButton
                                label="그만두기"
                                onPress={() => p.send("cancel")}
                              />
                            </View>
                          </If>
                          <Each of={s().panels} key="index">
                            {(entry) => (
                              <Text class="text-muted-foreground">
                                {entry()}
                              </Text>
                            )}
                          </Each>
                          <If when={!split() && (!reader() || expanded())}>
                            {actions(s)}
                          </If>
                        </View>
                      )}
                    >
                      {(item, index) => (
                        <View
                          class="w-full self-center pt-7"
                          style={{
                            maxWidth: width(),
                            paddingHorizontal: wide() ? 36 : 20,
                          }}
                        >
                          <NarrationRow
                            item={item}
                            index={index}
                            story={s()}
                            layout={layout()}
                            mode={mode()}
                            onToggleMedia={media}
                          />
                        </View>
                      )}
                    </List>
                    <If
                      when={!cinema() && !following() && s().history.length > 1}
                    >
                      <View class="items-end px-4">
                        <CompactGhostButton
                          label="맨 아래로 ↓"
                          onPress={() => bottom(true)}
                        />
                      </View>
                    </If>
                    <If when={reader()}>
                      <View
                        class="flex-row items-center justify-between px-3"
                        style={{ minHeight: tablet() ? 70 : 48 }}
                      >
                        <View class="flex-row items-center">
                          <CompactGhostButton
                            label="‹"
                            accessibilityLabel="앞 장"
                            disabled={!page()}
                            onPress={() => navigate(page() - 1)}
                          />
                          <Text class="text-muted-foreground">{`${page() + 1} / ${s().history.length}`}</Text>
                          <CompactGhostButton
                            label="›"
                            accessibilityLabel="다음 장"
                            disabled={page() + 1 >= s().history.length}
                            onPress={() => navigate(page() + 1)}
                          />
                        </View>
                        <If when={!wide()}>
                          <Bookmark story={s()} page={page()} go={navigate} />
                        </If>
                        <CompactGhostButton
                          label={
                            expanded()
                              ? "본문으로"
                              : s().choices.length
                                ? "다음 행동 고르기"
                                : "직접 쓰기"
                          }
                          onPress={() => {
                            expanded.update((x) => !x);
                            if (expanded()) queueMicrotask(() => bottom(true));
                          }}
                        />
                      </View>
                    </If>
                    <If
                      when={
                        !split() && (!reader() || expanded() || !!p.draft())
                      }
                    >
                      <View
                        class="w-full self-center"
                        style={{
                          maxWidth: width(),
                          paddingHorizontal: wide() ? 36 : 20,
                        }}
                      >
                        {editor()}
                      </View>
                    </If>
                  </View>
                  <If when={split()}>
                    <View
                      class="shrink-0 border-l border-border"
                      style={{
                        width: Math.min(510, windowSize().width * 0.345),
                        paddingHorizontal: tablet() ? 32 : 20,
                      }}
                    >
                      <Scroll
                        class="flex-1"
                        keyboardShouldPersistTaps="handled"
                      >
                        {actions(s)}
                      </Scroll>
                      {editor()}
                    </View>
                  </If>
                </View>
              </View>
            }
          >
            {sidebar(s, true)}
          </If>
        </View>
      )}
    </If>
  );
}
