import {
  computed,
  effect,
  Image,
  Keyboard,
  keyboardFrame,
  reduceMotion,
  safeArea,
  Scroll,
  signal,
  Text,
  token,
  untracked,
  View,
  windowSize,
  type InputRef,
  type ScrollEvent,
  type ScrollRef,
} from "nsh";
import { Button, Input, Tab, Tabs } from "nsh/base";
import type { Mode, Props, Story } from "./state";
import { CinemaStage } from "./StoryCinema";
import {
  CompactGhostButton,
  DangerGhostButton,
  FolioStatusRow,
  formatChoiceMarker,
  getTypography,
  isTouchPlatform,
  NarrationBlocks,
  PrimaryButton,
  RiskBadge,
} from "./StoryShared";
import { ConversationSidebar } from "./StorySidebar";

const MODE_OPTIONS: readonly { mode: Mode; label: string }[] = [
  { mode: "chat", label: "채팅" },
  { mode: "reader", label: "소설" },
  { mode: "visual_novel", label: "시네마" },
];

function NovelChapterHeader(props: { story: Story; narrow: boolean }) {
  const turnLabel = computed(() => String(props.story.turn).padStart(2, "0"));
  const hasBackdrop = computed(() => props.story.background.trim().length > 0);
  const hasLocation = computed(() => props.story.location.trim().length > 0);

  return (
    <If when={hasBackdrop() || hasLocation()}>
      <View
        class="w-full gap-3 border-l-2 border-primary/35 pl-4"
        classList={{
          "flex-row items-end": !props.narrow && hasBackdrop(),
        }}
      >
        <View
          class="gap-1.5"
          style={!props.narrow && hasBackdrop() ? { width: 148 } : undefined}
        >
          <Text
            class="text-foreground"
            style={{
              fontFamily: "serif",
              fontSize: props.narrow ? 44 : 64,
              lineHeight: props.narrow ? 46 : 64,
              letterSpacing: -2,
              fontVariant: ["tabular-nums"],
            }}
          >
            {turnLabel()}
          </Text>
          <If when={hasLocation()}>
            <Text
              class="text-xs text-muted-foreground"
              style={{ fontFamily: "serif", letterSpacing: 2.2 }}
            >
              {props.story.location}
            </Text>
          </If>
        </View>

        <If when={hasBackdrop()}>
          <View class="min-w-0 flex-1 overflow-hidden rounded-lg border border-border/60 bg-card">
            <Image
              src={props.story.background}
              accessibilityLabel={props.story.location || props.story.title}
              style={{
                width: "100%",
                height: props.narrow ? 112 : 148,
                objectFit: "cover",
                objectPosition: "50% 65%",
                filter: "saturate(0.92)",
              }}
            />
          </View>
        </If>
      </View>
    </If>
  );
}

function ChoicesSection(props: {
  story: Story;
  mode: Mode;
  onSelectChoice: (id: string) => void;
  onRefreshChoices: () => void;
}) {
  const folded = signal(false);
  const cardMinH = isTouchPlatform() ? 52 : 46;
  const visible = computed(
    () => !props.story.busy && props.story.choices.length > 0,
  );
  const activeChoices = computed(() =>
    folded() ? [] : props.story.choices,
  );

  return (
    <If when={visible()}>
      <View class="w-full gap-2.5">
        <View class="w-full flex-row flex-wrap items-center gap-2">
          <View class="min-w-[80px] flex-1 flex-row items-center gap-3">
            <Text
              role="header"
              class="text-xs font-semibold text-muted-foreground"
            >
              선택지
            </Text>
            <View class="h-[1px] flex-1 bg-border/60" />
          </View>
          <View class="shrink-0 flex-row items-center gap-1">
            <CompactGhostButton
              label="다시 생성"
              onPress={props.onRefreshChoices}
            />
            <CompactGhostButton
              label={folded() ? "펼치기" : "접기"}
              expanded={!folded()}
              onPress={() => folded.update((open) => !open)}
            />
          </View>
        </View>

        <View class="w-full gap-2">
          <Each of={activeChoices()} key={(choice) => choice.id}>
            {(choice, index) => {
              const isFixed = () => choice().id.startsWith("fixed:");
              const isChat = () => props.mode === "chat";
              const isReader = () => props.mode === "reader";
              const isCinema = () => props.mode === "visual_novel";

              return (
                <Button
                  onPress={() => props.onSelectChoice(choice().id)}
                  class="w-full flex-row items-center gap-3 py-2 hover:bg-accent/55 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
                  classList={{
                    "border-b border-border/60 px-1": isChat(),
                    "rounded-md border border-border border-l-2 border-l-primary/60 bg-muted/75 px-3 hover:border-ring":
                      isCinema(),
                    "rounded-lg border-b border-transparent px-2 hover:border-primary/50":
                      isReader(),
                  }}
                  style={{
                    minHeight: cardMinH,
                    transitionProperty: "transform, background-color, border-color",
                    transitionDuration: 180,
                  }}
                  activeStyle={
                    reduceMotion()
                      ? { opacity: 0.84 }
                      : { opacity: 0.86, scale: 0.985 }
                  }
                >
                  <View
                    class="shrink-0 items-center justify-center"
                    style={{ width: 26, height: 26 }}
                  >
                    <Text
                      class="text-sm font-semibold"
                      classList={{
                        "text-muted-foreground": isFixed(),
                        "text-primary": !isFixed(),
                      }}
                      style={{
                        fontFamily: isCinema() ? "monospace" : "serif",
                        fontVariant: ["tabular-nums"],
                      }}
                    >
                      {formatChoiceMarker(props.mode, index())}
                    </Text>
                  </View>

                  <View class="min-w-0 flex-1 items-start gap-0.5">
                    <Text
                      class="font-medium"
                      classList={{
                        "text-primary": isChat(),
                        "text-foreground": !isChat(),
                      }}
                      style={{
                        fontSize: 15,
                        fontFamily: isReader() ? "serif" : "sans-serif",
                      }}
                    >
                      {choice().label}
                    </Text>
                    <If when={choice().hint.trim().length > 0}>
                      <Text
                        class="text-xs text-muted-foreground"
                        style={{ lineHeight: 19 }}
                      >
                        {choice().hint}
                      </Text>
                    </If>
                  </View>

                  <If when={!isFixed() && choice().risk.trim().length > 0}>
                    <RiskBadge risk={choice().risk} />
                  </If>

                  <If when={isCinema()}>
                    <Text class="text-xs text-muted-foreground">→</Text>
                  </If>
                </Button>
              );
            }}
          </Each>
        </View>
      </View>
    </If>
  );
}

export function StoryScreen(p: Props) {
  let scrollRef: ScrollRef | undefined;
  let inputRef: InputRef | undefined;
  let previousScroll: { y: number; end: number } | null = null;

  const story = computed(() => p.state().story);
  const layout = computed(() => p.state().layout);
  const mode = computed<Mode>(() => layout().mode);
  const typography = computed(() => getTypography(layout()));

  const following = signal((untracked(story)?.history.length ?? 0) > 1);
  const drawerOpen = signal(false);

  const isWide = computed(() => windowSize().width >= 760);
  const isNarrow = computed(() => windowSize().width <= 520);
  const showSideRail = computed(() => mode() === "chat" && isWide());
  const showDrawerToggle = computed(() => mode() === "chat" && !isWide());

  const hardwareKeyboard = computed(() => {
    const settings = p.state().settings;
    return Boolean(settings?.hardwareKeyboard ?? settings?.hardware_keyboard);
  });

  const bottomKeyboardInset = computed(() =>
    hardwareKeyboard() ? 0 : keyboardFrame().height,
  );

  const latestBlockKey = computed(() => {
    const current = story();
    if (!current || current.history.length === 0) return "";
    const last = current.history[current.history.length - 1];
    return `${current.id}:${current.room}:${last.id}:${last.turn}`;
  });

  effect(() => {
    const currentMode = mode();
    const _turnKey = latestBlockKey();
    if (currentMode === "visual_novel") {
      following.set(false);
      queueMicrotask(() => {
        scrollRef?.scrollTo({ y: 0, animated: false });
      });
    }
    if (currentMode !== "chat") {
      drawerOpen.set(false);
    }
  });

  effect(() => {
    if (isWide() && untracked(drawerOpen)) {
      drawerOpen.set(false);
    }
  });

  const showComposer = computed(() => {
    const current = story();
    if (!current) return false;
    return (
      current.play !== "novel" ||
      current.edit ||
      current.choices.length === 0 ||
      p.draft().length > 0
    );
  });

  const canSend = computed(() => {
    const current = story();
    return Boolean(current && !current.busy && p.draft().trim().length > 0);
  });

  const submitDraft = () => {
    inputRef?.commitComposition();
    const current = untracked(story);
    const text = p.draft().trim();
    if (!current || current.busy || text.length === 0) return;
    Keyboard.dismiss();
    following.set(true);
    scrollRef?.scrollToEnd({ animated: false });
    p.send("submit", text);
    p.setDraft("");
  };

  const handleModeChange = (nextMode: Mode) => {
    if (nextMode === untracked(mode)) return;
    if (nextMode === "visual_novel") {
      following.set(false);
    } else {
      following.set((untracked(story)?.history.length ?? 0) > 1);
    }
    p.send("mode", nextMode);
  };

  const handleScroll = (event: ScrollEvent) => {
    const bottom = Math.max(0, event.contentSize.height - event.size.height);
    const offset = event.offset.y;
    const previous = previousScroll;
    previousScroll = { y: offset, end: bottom };
    if (offset + 24 >= bottom) {
      following.set(true);
    } else if (previous && Math.abs(previous.end - bottom) < 1 && offset < previous.y) {
      following.set(false);
    }
  };

  const jumpToBottom = () => {
    following.set(true);
    scrollRef?.scrollToEnd({ animated: !reduceMotion() });
  };

  const handleToggleMedia = (blockId: string, paragraph: number) => {
    p.send("media", { id: blockId, paragraph });
  };

  const handleSelectChoice = (id: string) => {
    if (untracked(mode) !== "visual_novel") {
      following.set(true);
    }
    p.send("choice", id);
  };

  const headerMinH = isTouchPlatform() ? 52 : 48;

  return (
    <If when={story()}>
      {(currentStory) => (
        <View
          class="flex-1 bg-background"
          style={{
            paddingTop: safeArea().top,
            paddingBottom: bottomKeyboardInset(),
          }}
        >
          <View
            class="w-full flex-row items-center justify-between gap-2 border-b border-border bg-background px-3"
            style={{ minHeight: headerMinH }}
          >
            <View class="min-w-0 flex-1 flex-row items-center gap-2">
              <Button
                onPress={() => p.send("back")}
                class="shrink-0 items-center justify-center rounded-(--radius) px-2 py-1.5 hover:bg-accent/70 active:bg-accent focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
                style={{ minHeight: isTouchPlatform() ? 40 : 32 }}
              >
                <Text class="text-sm font-medium text-primary">← 뒤로</Text>
              </Button>

              <If when={showDrawerToggle()}>
                <Button
                  onPress={() => drawerOpen.update((open) => !open)}
                  expanded={drawerOpen()}
                  accessibilityLabel="대화 목록"
                  class="shrink-0 items-center justify-center rounded-(--radius) border border-border bg-card px-2.5 py-1 hover:bg-accent/70 active:bg-accent focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
                  style={{ minHeight: isTouchPlatform() ? 38 : 30 }}
                >
                  <Text class="text-xs font-medium text-foreground">대화</Text>
                </Button>
              </If>

              <Text
                role="header"
                class="min-w-0 flex-1 line-clamp-1 text-base font-semibold text-foreground"
                style={{
                  fontFamily: mode() === "reader" ? "serif" : "sans-serif",
                }}
              >
                {currentStory().title || "이야기"}
              </Text>
            </View>

            <View class="shrink-0 flex-row items-center gap-1">
              <If when={currentStory().undo}>
                <CompactGhostButton
                  label="되돌리기"
                  disabled={currentStory().busy}
                  onPress={() => p.send("undo")}
                />
              </If>
              <Button
                onPress={() => p.panel("menu")}
                accessibilityLabel="이야기 메뉴"
                class="items-center justify-center rounded-(--radius) px-2.5 py-1.5 hover:bg-accent/70 active:bg-accent focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
                style={{
                  minWidth: isTouchPlatform() ? 40 : 34,
                  minHeight: isTouchPlatform() ? 40 : 32,
                }}
              >
                <Text class="text-base font-semibold text-foreground">⋯</Text>
              </Button>
            </View>
          </View>

          <View class="min-h-0 flex-1 flex-row">
            <If when={showSideRail()}>
              <ConversationSidebar
                packs={p.state().packs}
                story={currentStory()}
                hasDraft={p.draft().trim().length > 0}
                onSelectPack={(packId) => p.send("open", packId)}
                onSelectRoom={(packId, roomId) =>
                  p.send("room", { id: packId, room: roomId })
                }
              />
            </If>

            <If
              when={showDrawerToggle() && drawerOpen()}
              else={
                <View class="min-h-0 min-w-0 flex-1 bg-background">
                  <View class="w-full max-w-[620px] self-center flex-row items-center gap-2 px-3 py-1.5">
                    <Tabs
                      orientation="horizontal"
                      accessibilityLabel="읽기 화면 모드"
                      class="flex-1 flex-row items-center rounded-xl border border-border bg-muted p-1"
                      indicatorClass="inset-y-1 rounded-lg border border-border/80 bg-card shadow-xs"
                    >
                      <Each of={MODE_OPTIONS} key={(item) => item.mode}>
                        {(item) => {
                          const selected = () => mode() === item().mode;
                          return (
                            <Tab
                              selected={selected()}
                              onPress={() => handleModeChange(item().mode)}
                              class="flex-1 items-center justify-center rounded-lg px-2 py-1.5 focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-ring"
                              style={{ minHeight: isTouchPlatform() ? 38 : 32 }}
                            >
                              <Text
                                class="text-xs font-medium"
                                classList={{
                                  "font-semibold text-foreground": selected(),
                                  "text-muted-foreground": !selected(),
                                }}
                              >
                                {item().label}
                              </Text>
                            </Tab>
                          );
                        }}
                      </Each>
                    </Tabs>

                    <CompactGhostButton
                      label="화면 설정"
                      onPress={() => p.panel("appearance")}
                    />
                  </View>

                  <Scroll
                    ref={scrollRef}
                    testID="reading-scroll"
                    class="min-h-0 flex-1 bg-background"
                    keyboardDismissMode="on-drag"
                    keyboardShouldPersistTaps="handled"
                    onScroll={handleScroll}
                  >
                    <View
                      class="w-full max-w-[620px] shrink-0 self-center gap-6 px-4 py-4"
                      style={{ paddingBottom: 28 + safeArea().bottom }}
                      onLayout={() => {
                        if (mode() !== "visual_novel" && untracked(following)) {
                          scrollRef?.scrollToEnd({ animated: false });
                        }
                      }}
                    >
                      <If when={mode() !== "chat" || currentStory().play !== "chat"}>
                        <FolioStatusRow story={currentStory()} />
                      </If>

                      <If when={mode() === "visual_novel"}>
                        <CinemaStage
                          story={currentStory()}
                          layout={layout()}
                          onToggleMedia={handleToggleMedia}
                        />
                      </If>

                      <If when={mode() === "reader"}>
                        <View class="w-full gap-5">
                          <NovelChapterHeader
                            story={currentStory()}
                            narrow={isNarrow()}
                          />
                          <NarrationBlocks
                            story={currentStory()}
                            layout={layout()}
                            mode="reader"
                            onToggleMedia={handleToggleMedia}
                          />
                        </View>
                      </If>

                      <If when={mode() === "chat"}>
                        <NarrationBlocks
                          story={currentStory()}
                          layout={layout()}
                          mode="chat"
                          onToggleMedia={handleToggleMedia}
                        />
                      </If>

                      <If when={currentStory().preview.trim().length > 0}>
                        <View class="w-full flex-row items-stretch gap-3">
                          <View class="w-[2px] rounded-full bg-primary/50" />
                          <Text
                            class="min-w-0 flex-1 text-foreground"
                            style={{
                              fontFamily: typography().fontFamily,
                              fontSize: typography().fontSize,
                              lineHeight: typography().lineHeight,
                            }}
                          >
                            {currentStory().preview}
                          </Text>
                        </View>
                      </If>

                      <If when={currentStory().busy}>
                        <View class="w-full flex-row flex-wrap items-center justify-between gap-3 rounded-xl border border-primary/35 bg-card px-3.5 py-2.5">
                          <View class="flex-row items-center gap-2.5">
                            <View
                              class="h-2 w-2 rounded-full bg-primary"
                              style={
                                reduceMotion()
                                  ? undefined
                                  : {
                                      animationName: "pulse",
                                      animationDuration: "1400ms",
                                      animationIterationCount: "infinite",
                                    }
                              }
                            />
                            <Text class="text-xs font-medium text-muted-foreground">
                              생성 중...
                            </Text>
                          </View>
                          <DangerGhostButton
                            label="그만두기"
                            onPress={() => p.send("cancel")}
                          />
                        </View>
                      </If>

                      <If when={p.state().notice.trim().length > 0}>
                        <View class="w-full rounded-lg border-l-2 border-destructive bg-destructive/10 px-3 py-2">
                          <Text class="text-xs text-foreground">
                            {p.state().notice}
                          </Text>
                        </View>
                      </If>

                      <If when={currentStory().panels.length > 0}>
                        <View class="w-full gap-1.5 rounded-xl border border-border/70 bg-muted/60 px-3.5 py-2.5">
                          <Each of={currentStory().panels} key="index">
                            {(entry) => (
                              <If when={entry().trim().length > 0}>
                                <Text class="text-xs text-muted-foreground">
                                  {entry()}
                                </Text>
                              </If>
                            )}
                          </Each>
                        </View>
                      </If>

                      <ChoicesSection
                        story={currentStory()}
                        mode={mode()}
                        onSelectChoice={handleSelectChoice}
                        onRefreshChoices={() => p.send("refreshChoices")}
                      />
                    </View>
                  </Scroll>

                  <View
                    class="w-full border-t border-border bg-muted px-4 pt-1.5"
                    style={{ paddingBottom: Math.max(8, safeArea().bottom + 8) }}
                  >
                    <View class="w-full max-w-[620px] self-center gap-1.5">
                      <View class="w-full flex-row flex-wrap items-center justify-between gap-1">
                        <View class="flex-row items-center gap-1">
                          <CompactGhostButton
                            label="진행·모듈"
                            onPress={() => p.panel("modules")}
                          />
                          <CompactGhostButton
                            label="이미지"
                            onPress={() => p.panel("gallery")}
                          />
                        </View>

                        <Button
                          onPress={jumpToBottom}
                          class="items-center justify-center rounded-(--radius) px-2.5 py-1 hover:bg-accent/75 active:bg-accent focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
                          classList={{
                            "border border-primary/35 bg-primary/10": !following(),
                          }}
                          style={{ minHeight: isTouchPlatform() ? 38 : 30 }}
                        >
                          <Text
                            class="text-xs font-medium"
                            classList={{
                              "text-primary": !following(),
                              "text-muted-foreground": following(),
                            }}
                          >
                            맨 아래로 ↓
                          </Text>
                        </Button>
                      </View>

                      <If when={showComposer()}>
                        <View class="w-full flex-row items-center gap-2 pb-0.5">
                          <Input
                            ref={inputRef}
                            value={p.draft()}
                            onChange={({ value }) => p.setDraft(value)}
                            onSubmit={submitDraft}
                            placeholder={
                              mode() === "chat" && currentStory().speaker.trim()
                                ? `${currentStory().speaker}에게 답하기`
                                : "무엇을 하나요? 자유롭게 써 보세요"
                            }
                            returnKeyType="send"
                            submitBehavior="submit"
                            accessibilityLabel="이야기 입력"
                            class="min-w-0 flex-1 rounded-full border border-input bg-card px-4 py-2 text-sm text-foreground focus:border-ring"
                            style={{
                              minHeight: isTouchPlatform() ? 44 : 38,
                              placeholderColor: token("muted-foreground"),
                            }}
                          />
                          <PrimaryButton
                            label="보내기"
                            disabled={!canSend()}
                            onPress={submitDraft}
                          />
                        </View>
                      </If>
                    </View>
                  </View>
                </View>
              }
            >
              <ConversationSidebar
                packs={p.state().packs}
                story={currentStory()}
                hasDraft={p.draft().trim().length > 0}
                compactDrawer
                onSelectPack={(packId) => p.send("open", packId)}
                onSelectRoom={(packId, roomId) =>
                  p.send("room", { id: packId, room: roomId })
                }
                onCloseDrawer={() => drawerOpen.set(false)}
              />
            </If>
          </View>
        </View>
      )}
    </If>
  );
}
