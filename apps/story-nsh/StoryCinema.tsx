import {
  computed,
  Image,
  List,
  reduceMotion,
  signal,
  Text,
  untracked,
  View,
  windowSize,
} from "nsh";
import { Button } from "nsh/base";
import type { Block, Layout, Mode, Story } from "./state";
import {
  clampStep,
  getTypography,
  isTerminalPlatform,
  isTouchPlatform,
  MediaCueView,
  NarrationRow,
  ProseMarkdown,
  splitParagraphs,
  stripSpeakerPrefix,
} from "./StoryShared";

interface StepState {
  blockId: string;
  turn: number;
  textLen: number;
  index: number;
}

const STAGE_BG = "#111419";
const HEADER_FG = "#f8fafb";
const HEADER_QUIET = "rgba(248, 250, 251, 0.78)";
const SPEAKER_FG = "#e8c4ac";
const DIALOGUE_FG = "#f3f4f6";
const BAR_FG = "#d7dbe1";
const COUNT_FG = "#aeb6c2";
const BAR_RULE = "rgba(255, 255, 255, 0.15)";
const HOVER_WASH = "rgba(248, 250, 251, 0.11)";
const FOCUS_RING = "#6599ae";
const SUBTLE_SHADOW = "0 1px 6px rgba(0, 0, 0, 0.72)";
const DIALOGUE_SHADOW = "0 1px 10px rgba(0, 0, 0, 0.78)";

function resolveStep(
  block: Block | null,
  paragraphCount: number,
  saved: StepState | null,
): number {
  if (!block || paragraphCount <= 0) return 0;
  const last = Math.max(0, paragraphCount - 1);
  if (
    saved &&
    saved.blockId === block.id &&
    saved.turn === block.turn &&
    saved.textLen === block.text.length
  ) {
    return Math.min(saved.index, last);
  }
  return 0;
}

function CinemaHeaderButton(props: {
  label: string;
  accessibilityLabel: string;
  onPress: () => void;
  compact: boolean;
  quiet?: boolean;
  glyph?: boolean;
}) {
  const touch = isTouchPlatform();
  return (
    <Button
      onPress={props.onPress}
      accessibilityLabel={props.accessibilityLabel}
      class="shrink-0 items-center justify-center rounded-md"
      style={{
        minWidth: props.glyph ? (touch ? 44 : 32) : touch ? 40 : 32,
        minHeight: touch ? 44 : 32,
        paddingHorizontal: props.glyph ? 4 : props.compact ? 6 : 8,
        transitionProperty: "opacity, background-color, transform",
        transitionDuration: reduceMotion() ? 0 : 120,
      }}
      hoverStyle={{ backgroundColor: HOVER_WASH }}
      activeStyle={
        reduceMotion() ? { opacity: 0.72 } : { opacity: 0.72, scale: 0.97 }
      }
      focusVisibleStyle={{
        outlineWidth: 2,
        outlineOffset: 2,
        outlineColor: FOCUS_RING,
      }}
    >
      <Text
        class={props.glyph ? "font-normal" : "font-medium"}
        style={{
          color: props.quiet ? HEADER_QUIET : HEADER_FG,
          fontSize: props.glyph
            ? props.compact
              ? 20
              : 22
            : props.compact
              ? 12.5
              : 13.5,
          lineHeight: props.glyph ? (props.compact ? 22 : 24) : undefined,
          textShadow: SUBTLE_SHADOW,
        }}
      >
        {props.label}
      </Text>
    </Button>
  );
}

function CinemaStepButton(props: {
  glyph: string;
  accessibilityLabel: string;
  disabled: boolean;
  compact: boolean;
  onPress: () => void;
}) {
  const touch = isTouchPlatform();
  return (
    <Button
      onPress={props.onPress}
      disabled={props.disabled}
      accessibilityLabel={props.accessibilityLabel}
      class="shrink-0 items-center justify-center rounded-md"
      style={{
        minWidth: touch ? 44 : 32,
        minHeight: touch ? 44 : 32,
        transitionProperty: "opacity, background-color, transform",
        transitionDuration: reduceMotion() ? 0 : 120,
      }}
      hoverStyle={{ backgroundColor: HOVER_WASH }}
      activeStyle={
        reduceMotion() ? { opacity: 0.72 } : { opacity: 0.72, scale: 0.96 }
      }
      focusVisibleStyle={{
        outlineWidth: 2,
        outlineOffset: 2,
        outlineColor: FOCUS_RING,
      }}
      disabledStyle={{ opacity: 0.32 }}
    >
      <Text
        style={{
          color: BAR_FG,
          fontSize: props.compact ? 19 : 21,
          lineHeight: props.compact ? 20 : 22,
        }}
      >
        {props.glyph}
      </Text>
    </Button>
  );
}

export function CinemaStage(props: {
  story: Story;
  layout: Layout;
  onToggleMedia: (blockId: string, paragraph: number) => void;
  height: number;
  onBack: () => void;
  onSettings: () => void;
  onMenu: () => void;
  onMode: (mode: Mode) => void;
}) {
  const backlog = signal(false);
  const step = signal<StepState | null>(null);
  const measuredWidth = signal(0);

  const stageWidth = computed(() => {
    const measured = measuredWidth();
    return measured > 0 ? measured : windowSize().width;
  });
  const compact = computed(() => stageWidth() <= 565);
  const wide = computed(() => stageWidth() >= 860);
  const terminal = isTerminalPlatform();

  const stageMinHeight = computed(() => {
    if (terminal) return 0;
    if (props.height > 0) return props.height;
    return compact() ? 360 : 460;
  });

  const latestBlock = computed<Block | null>(() => {
    const history = props.story.history;
    return history.length > 0 ? history[history.length - 1] : null;
  });

  const paragraphs = computed(() => {
    const block = latestBlock();
    if (!block) return [];
    const list = splitParagraphs(block.text);
    if (list.length > 0) return list;
    const trimmed = block.text.trim();
    return trimmed ? [trimmed] : [];
  });

  const currentIndex = computed(() =>
    resolveStep(latestBlock(), paragraphs().length, step()),
  );

  const activeParagraph = computed(() => {
    const list = paragraphs();
    if (list.length === 0) return "";
    const raw = list[currentIndex()] ?? list[0] ?? "";
    const text = stripSpeakerPrefix(raw, props.story.speaker);
    if (
      !wide() ||
      text.length < 30 ||
      text.length > 65 ||
      /[\n*_`\[\]]/.test(text)
    )
      return text;
    const breaks = [...text.matchAll(/[.!?。！？,] +/g)].map(
      (m) => m.index! + 1,
    );
    const cut = breaks.find(
      (i) => i > text.length * 0.3 && i < text.length * 0.7,
    );
    return cut
      ? `${text.slice(0, cut)}  \n${text.slice(cut).trimStart()}`
      : text;
  });

  const stepTo = (target: number) => {
    const block = untracked(latestBlock);
    if (!block) return;
    const total = untracked(paragraphs).length;
    const bounded = Math.max(0, Math.min(target, Math.max(0, total - 1)));
    step.set({
      blockId: block.id,
      turn: block.turn,
      textLen: block.text.length,
      index: bounded,
    });
  };

  const dialogueTypography = computed(() => {
    const base = getTypography(props.layout);
    if (wide())
      return {
        ...base,
        fontSize: base.fontSize + 4,
        lineHeight: base.lineHeight + 6,
      };
    if (!compact()) return base;
    const size = Math.max(14, base.fontSize - 1);
    const leadingStep = clampStep(props.layout.leading);
    const lineHeight = Math.round(size * (1.6 + 0.2 * leadingStep));
    return { fontFamily: base.fontFamily, fontSize: size, lineHeight };
  });

  const headerTitle = computed(() => {
    const title = props.story.title.trim() || "이야기";
    const loc = props.story.location.trim();
    return loc ? `${title}  /  ${loc}` : title;
  });

  const stageLabel = computed(() => {
    const loc = props.story.location.trim();
    const spk = props.story.speaker.trim();
    if (loc && spk) return `${loc}, ${spk}`;
    if (loc) return loc;
    if (spk) return spk;
    return "장면 무대";
  });

  const previousCount = computed(() =>
    Math.max(0, props.story.history.length - 1),
  );

  const portraitFrame = computed(() => {
    if (compact()) {
      return {
        top: 0 as const,
        right: "-4%" as const,
        width: "77%" as const,
        height: "93%" as const,
      };
    }
    if (wide()) {
      return {
        top: "6%" as const,
        right: "-3%" as const,
        width: "74%" as const,
        height: "78%" as const,
      };
    }
    return {
      top: "7%" as const,
      right: "-4%" as const,
      width: "76%" as const,
      height: "78%" as const,
    };
  });

  const touch = isTouchPlatform();

  return (
    <View class="w-full">
      <View style={{ display: backlog() ? "none" : "flex" }}>
        <View
          accessibilityLabel={stageLabel()}
          class="relative w-full overflow-hidden"
          style={{
            backgroundColor: STAGE_BG,
            minHeight: stageMinHeight(),
          }}
          onLayout={({ bounds }) => {
            const width = bounds.size.width;
            if (width > 0 && Math.abs(untracked(measuredWidth) - width) > 1) {
              measuredWidth.set(width);
            }
          }}
        >
          <View
            style={{
              position: "absolute",
              top: 0,
              right: 0,
              bottom: 0,
              left: 0,
              zIndex: 1,
              pointerEvents: "none",
              backgroundImage:
                props.story.background.trim().length > 0 && !terminal
                  ? undefined
                  : "linear-gradient(180deg, #161b22 0%, #111419 60%, #0d1117 100%)",
            }}
          >
            <If when={props.story.background.trim().length > 0 && !terminal}>
              <Image
                src={props.story.background}
                accessibilityElementsHidden
                style={{
                  width: "100%",
                  height: "100%",
                  objectFit: "cover",
                  objectPosition: "32% 60%",
                  opacity: 0.84,
                }}
              />
            </If>
          </View>

          <If when={props.story.portrait.trim().length > 0 && !terminal}>
            <View
              style={{
                position: "absolute",
                top: portraitFrame().top,
                right: portraitFrame().right,
                width: portraitFrame().width,
                height: portraitFrame().height,
                zIndex: 2,
                pointerEvents: "none",
                maskImage:
                  "linear-gradient(90deg, transparent 0%, rgba(0, 0, 0, 0.52) 18%, #000000 40%, #000000 100%)",
              }}
            >
              <View
                style={{
                  width: "100%",
                  height: "100%",
                  maskImage:
                    "linear-gradient(180deg, transparent 0%, #000000 6%, #000000 67%, transparent 99%)",
                }}
              >
                <Image
                  src={props.story.portrait}
                  accessibilityLabel={props.story.speaker || props.story.title}
                  style={{
                    width: "100%",
                    height: "100%",
                    objectFit: "cover",
                    objectPosition: "50% 0%",
                    transform: "scaleX(-1)",
                  }}
                />
              </View>
            </View>
          </If>

          <View
            style={{
              position: "absolute",
              top: 0,
              right: 0,
              bottom: 0,
              left: 0,
              zIndex: 3,
              pointerEvents: "none",
              backgroundImage:
                "linear-gradient(180deg, rgba(8, 11, 16, 0.74) 0%, transparent 21%, transparent 43%, rgba(8, 12, 18, 0.36) 56%, rgba(12, 16, 22, 0.93) 77%, #0d1117 100%)",
            }}
          />

          <View
            class="relative w-full justify-between"
            style={{
              zIndex: 4,
              minHeight: stageMinHeight(),
            }}
          >
            <View
              class="w-full flex-row items-center justify-between gap-2"
              style={{
                minHeight: compact() ? 48 : 56,
                paddingHorizontal: compact() ? 12 : 20,
                paddingVertical: compact() ? 4 : 6,
              }}
            >
              <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
                <CinemaHeaderButton
                  label="‹"
                  accessibilityLabel="돌아가기"
                  onPress={props.onBack}
                  compact={compact()}
                  glyph
                />
                <Text
                  role="header"
                  class="min-w-0 flex-1 line-clamp-1 font-medium"
                  style={{
                    color: HEADER_FG,
                    fontSize: compact() ? 13 : 14.5,
                    letterSpacing: -0.2,
                    textShadow: SUBTLE_SHADOW,
                  }}
                >
                  {headerTitle()}
                </Text>
              </View>

              <View
                class="shrink-0 flex-row items-center"
                style={{ gap: compact() ? 2 : 6 }}
              >
                <CinemaHeaderButton
                  label="채팅"
                  accessibilityLabel="채팅"
                  onPress={() => props.onMode("chat")}
                  compact={compact()}
                  quiet
                />
                <CinemaHeaderButton
                  label="소설"
                  accessibilityLabel="소설"
                  onPress={() => props.onMode("reader")}
                  compact={compact()}
                  quiet
                />
                <CinemaHeaderButton
                  label="설정"
                  accessibilityLabel="설정"
                  onPress={props.onSettings}
                  compact={compact()}
                  quiet
                />
                <CinemaHeaderButton
                  label="⋯"
                  accessibilityLabel="이야기 메뉴"
                  onPress={props.onMenu}
                  compact={compact()}
                  glyph
                />
              </View>
            </View>

            <If when={!terminal}>
              <View
                class="flex-1"
                style={{ minHeight: compact() ? 96 : 132 }}
              />
            </If>

            <View
              class="w-full"
              style={{
                paddingHorizontal: compact() ? 18 : wide() ? 46 : 28,
                paddingBottom: compact() ? 10 : wide() ? 26 : 16,
              }}
            >
              <If when={latestBlock() !== null}>
                <View class="w-full">
                  <If when={props.story.speaker.trim().length > 0}>
                    <Text
                      class="font-semibold"
                      style={{
                        color: SPEAKER_FG,
                        fontSize: compact() ? 14 : wide() ? 20 : 16,
                        letterSpacing: -0.2,
                        textShadow: SUBTLE_SHADOW,
                      }}
                    >
                      {props.story.speaker}
                    </Text>
                  </If>

                  <If when={activeParagraph().length > 0}>
                    <View
                      class="w-full"
                      style={{
                        maxWidth: wide() ? 850 : 640,
                        marginTop: compact() ? 5 : 8,
                        marginBottom: compact() ? 8 : 13,
                        minHeight:
                          compact() || terminal
                            ? 0
                            : Math.round(dialogueTypography().lineHeight * 2),
                      }}
                    >
                      <ProseMarkdown
                        markdown={activeParagraph()}
                        typography={dialogueTypography()}
                        color={DIALOGUE_FG}
                        textShadow={DIALOGUE_SHADOW}
                        gap={8}
                      />
                    </View>
                  </If>
                </View>
              </If>

              <View
                class="w-full flex-row items-center justify-between gap-2"
                style={{
                  borderTopWidth: 1,
                  borderTopColor: BAR_RULE,
                  paddingTop: compact() ? 4 : 8,
                }}
              >
                <Button
                  onPress={() => backlog.update((open) => !open)}
                  expanded={backlog()}
                  accessibilityLabel="이전 장면 보기 / 접기"
                  class="flex-row items-center gap-2 rounded-md px-1.5"
                  style={{
                    minHeight: touch ? 44 : 34,
                    transitionProperty: "opacity, background-color, transform",
                    transitionDuration: reduceMotion() ? 0 : 120,
                  }}
                  hoverStyle={{ backgroundColor: HOVER_WASH }}
                  activeStyle={
                    reduceMotion()
                      ? { opacity: 0.72 }
                      : { opacity: 0.72, scale: 0.97 }
                  }
                  focusVisibleStyle={{
                    outlineWidth: 2,
                    outlineOffset: 2,
                    outlineColor: FOCUS_RING,
                  }}
                >
                  <Text
                    style={{
                      color: backlog() ? HEADER_FG : BAR_FG,
                      fontSize: compact() ? 14 : 15,
                    }}
                  >
                    ≡
                  </Text>
                  <Text
                    class="font-medium"
                    style={{
                      color: backlog() ? HEADER_FG : BAR_FG,
                      fontSize: compact() ? 13 : 14,
                    }}
                  >
                    이전 대화
                  </Text>
                </Button>

                <If when={paragraphs().length > 0}>
                  <View class="flex-row items-center gap-2">
                    <CinemaStepButton
                      glyph="‹"
                      accessibilityLabel="이전 문단"
                      disabled={currentIndex() <= 0}
                      compact={compact()}
                      onPress={() => stepTo(currentIndex() - 1)}
                    />
                    <Text
                      style={{
                        fontFamily: "serif",
                        color: COUNT_FG,
                        fontSize: compact() ? 13 : 14.5,
                        letterSpacing: 1.2,
                        fontVariant: ["tabular-nums"],
                      }}
                    >
                      {`${currentIndex() + 1} / ${paragraphs().length}`}
                    </Text>
                    <CinemaStepButton
                      glyph="›"
                      accessibilityLabel="다음 문단"
                      disabled={currentIndex() + 1 >= paragraphs().length}
                      compact={compact()}
                      onPress={() => stepTo(currentIndex() + 1)}
                    />
                  </View>
                </If>
              </View>
            </View>
          </View>
        </View>

        <If when={(latestBlock()?.media.length ?? 0) > 0}>
          <View
            class="w-full self-center gap-3 px-5 pt-4 pb-2"
            style={{ maxWidth: wide() ? 760 : 620 }}
          >
            <Each
              of={latestBlock()?.media ?? []}
              key={(cue, idx) => `${cue.paragraph}-${idx}-${cue.src}`}
            >
              {(cue) => (
                <MediaCueView
                  src={cue().src}
                  alt={cue().alt}
                  hidden={cue().hidden}
                  canToggle={!props.story.busy}
                  onToggle={() => {
                    const block = latestBlock();
                    if (block) {
                      props.onToggleMedia(block.id, cue().paragraph);
                    }
                  }}
                />
              )}
            </Each>
          </View>
        </If>
      </View>
      <If when={backlog()}>
        <View
          class="w-full border-t border-border/60 bg-background px-5 py-5"
          style={{ height: stageMinHeight() || 460 }}
        >
          <View
            class="w-full flex-1 self-center gap-4"
            style={{ maxWidth: wide() ? 760 : 620 }}
          >
            <View class="w-full flex-row items-center justify-between gap-2 border-b border-border/50 pb-2.5">
              <Text class="text-sm font-medium text-foreground">
                {previousCount() > 0
                  ? `지난 장면 · ${previousCount()}개`
                  : "전체 대화"}
              </Text>
              <Button
                onPress={() => backlog.set(false)}
                accessibilityLabel="이전 대화 접기"
                class="items-center justify-center rounded-md px-2.5 py-1 hover:bg-accent/70 active:bg-accent focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
                style={{ minHeight: touch ? 40 : 30 }}
              >
                <Text class="text-xs font-medium text-muted-foreground">
                  접기
                </Text>
              </Button>
            </View>

            <List
              class="flex-1"
              each={props.story.history}
              keyExtractor={(item) => item.id || "opening"}
              estimatedItemSize={300}
              initialScrollAtEnd
            >
              {(item, index) => (
                <View class="py-4">
                  <NarrationRow
                    item={item}
                    index={index}
                    story={props.story}
                    layout={props.layout}
                    mode="reader"
                    onToggleMedia={props.onToggleMedia}
                  />
                </View>
              )}
            </List>
          </View>
        </View>
      </If>
    </View>
  );
}
