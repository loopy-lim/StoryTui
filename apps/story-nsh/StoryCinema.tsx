import {
  computed,
  Image,
  reduceMotion,
  signal,
  Text,
  untracked,
  View,
  windowSize,
} from "nsh";
import { Button } from "nsh/base";
import type { Block, Layout, Story } from "./state";
import {
  getTypography,
  isTerminalPlatform,
  isTouchPlatform,
  MediaCueView,
  NarrationBlocks,
  PlayerEchoBar,
  ProseMarkdown,
  SecondaryButton,
  splitParagraphs,
  stripSpeakerPrefix,
} from "./StoryShared";

interface StepState {
  blockId: string;
  turn: number;
  textLen: number;
  index: number;
}

const SUBTLE_SHADOW = "0 1px 8px rgba(0, 0, 0, 0.85)";
const DIALOGUE_SHADOW = "0 2px 14px rgba(0, 0, 0, 0.9)";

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

function clampWidth(value: number, min: number, max: number): number {
  return Math.max(min, Math.min(max, value));
}

function CinemaStepButton(props: {
  label: string;
  accessibilityLabel: string;
  disabled: boolean;
  onPress: () => void;
}) {
  const minHeight = isTouchPlatform() ? 38 : 30;
  return (
    <Button
      onPress={props.onPress}
      disabled={props.disabled}
      accessibilityLabel={props.accessibilityLabel}
      class="items-center justify-center rounded-md border px-2.5 py-1"
      style={{
        minHeight,
        borderColor: "rgba(245, 239, 230, 0.17)",
        backgroundColor: "rgba(16, 19, 26, 0.74)",
        transitionProperty: "transform, background-color, border-color",
        transitionDuration: 180,
      }}
      hoverStyle={{
        borderColor: "rgba(230, 184, 124, 0.52)",
        backgroundColor: "rgba(34, 28, 23, 0.88)",
      }}
      activeStyle={
        reduceMotion()
          ? { backgroundColor: "rgba(43, 35, 28, 0.92)" }
          : { backgroundColor: "rgba(43, 35, 28, 0.92)", scale: 0.97 }
      }
      focusVisibleStyle={{
        outlineWidth: 2,
        outlineOffset: 2,
        outlineColor: "#f0c98d",
      }}
      disabledStyle={{ opacity: 0.32 }}
    >
      <Text
        class="text-xs font-medium"
        style={{ color: "rgba(245, 239, 230, 0.92)" }}
      >
        {props.label}
      </Text>
    </Button>
  );
}

export function CinemaStage(props: {
  story: Story;
  layout: Layout;
  onToggleMedia: (blockId: string, paragraph: number) => void;
}) {
  const backlog = signal(false);
  const step = signal<StepState | null>(null);
  const measuredWidth = signal(0);

  const stageWidth = computed(() => {
    const measured = measuredWidth();
    return measured > 0 ? measured : windowSize().width;
  });
  const compact = computed(() => stageWidth() <= 520);
  const textOnly = computed(
    () =>
      isTerminalPlatform() ||
      (!props.story.portrait.trim() && !props.story.background.trim()),
  );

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
    return stripSpeakerPrefix(raw, props.story.speaker);
  });

  const dotIndices = computed(() => {
    const total = paragraphs().length;
    if (total <= 1 || total > 8) return [];
    return Array.from({ length: total }, (_, idx) => idx);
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

  const typography = computed(() => getTypography(props.layout));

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

  return (
    <View class="w-full gap-4">
      <If when={(latestBlock()?.player.trim().length ?? 0) > 0}>
        <PlayerEchoBar text={latestBlock()?.player ?? ""} />
      </If>

      <View
        accessibilityLabel={stageLabel()}
        class="relative w-full overflow-hidden rounded-2xl border"
        style={{
          borderColor: "rgba(245, 239, 230, 0.15)",
          backgroundColor: "#0c0e13",
          boxShadow: "0 10px 28px rgba(0, 0, 0, 0.32)",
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
            backgroundImage: props.story.background.trim()
              ? undefined
              : "linear-gradient(135deg, #1a1e2a 0%, #10131c 50%, #090b10 100%)",
          }}
        >
          <If when={props.story.background.trim().length > 0}>
            <Image
              src={props.story.background}
              accessibilityElementsHidden
              style={{
                width: "100%",
                height: "100%",
                objectFit: "cover",
                objectPosition: compact() ? "18% 40%" : "22% 44%",
                filter: compact()
                  ? "brightness(0.45) blur(2px) saturate(0.9)"
                  : "brightness(0.56) contrast(1.06) saturate(0.94)",
                scale: compact() ? 1 : 1.02,
              }}
            />
          </If>
        </View>

        <If when={props.story.portrait.trim().length > 0 && !isTerminalPlatform()}>
          <View
            style={
              compact()
                ? {
                    position: "absolute",
                    top: 0,
                    left: 0,
                    right: 0,
                    height: clampWidth(stageWidth(), 260, 420),
                    zIndex: 2,
                    pointerEvents: "none",
                    maskImage:
                      "linear-gradient(180deg, #000000 0%, #000000 72%, transparent 100%)",
                  }
                : {
                    position: "absolute",
                    top: 0,
                    bottom: 0,
                    right: -8,
                    width: clampWidth(stageWidth() * 0.72, 320, 520),
                    zIndex: 2,
                    pointerEvents: "none",
                    maskImage:
                      "linear-gradient(90deg, transparent 0%, rgba(0, 0, 0, 0.38) 12%, #000000 28%, #000000 100%)",
                  }
            }
          >
            <Image
              src={props.story.portrait}
              accessibilityLabel={props.story.speaker || props.story.title}
              style={{
                width: "100%",
                height: "100%",
                objectFit: "cover",
                objectPosition: "50% 0%",
                filter: "contrast(1.03) saturate(0.96)",
              }}
            />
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
              "linear-gradient(135deg, rgba(232, 173, 102, 0.14) 0%, transparent 45%, rgba(7, 9, 14, 0.48) 100%)",
          }}
        />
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
              "radial-gradient(circle at 50% 42%, transparent 50%, rgba(7, 9, 14, 0.58) 100%)",
          }}
        />

        <View
          style={{
            position: "absolute",
            top: 0,
            left: 0,
            right: 0,
            height: "28%",
            zIndex: 4,
            pointerEvents: "none",
            backgroundImage:
              "linear-gradient(180deg, rgba(9, 11, 16, 0.64) 0%, rgba(9, 11, 16, 0.18) 50%, transparent 100%)",
          }}
        />
        <View
          style={{
            position: "absolute",
            bottom: 0,
            left: 0,
            right: 0,
            height: compact() ? "70%" : "72%",
            zIndex: 4,
            pointerEvents: "none",
            backgroundImage:
              "linear-gradient(0deg, rgba(10, 12, 17, 0.97) 0%, rgba(10, 12, 17, 0.80) 44%, transparent 100%)",
          }}
        />
        <View
          style={{
            position: "absolute",
            bottom: 0,
            left: 0,
            right: 0,
            height: "34%",
            zIndex: 4,
            pointerEvents: "none",
            backgroundImage:
              "linear-gradient(0deg, rgba(10, 12, 17, 0.98) 0%, rgba(10, 12, 17, 0.84) 55%, transparent 100%)",
          }}
        />

        <View
          class="relative w-full justify-between gap-3"
          style={{
            zIndex: 5,
            minHeight: textOnly() ? 0 : compact() ? 420 : 460,
            paddingLeft: compact() ? 16 : 26,
            paddingRight: compact() ? 16 : 26,
            paddingTop: compact() ? 14 : 18,
            paddingBottom: compact() ? 18 : 22,
          }}
        >
          <View class="w-full flex-row flex-wrap items-center justify-end gap-2.5">
            <If when={props.story.location.trim().length > 0}>
              <Text
                class="font-medium"
                style={{
                  fontSize: 11.5,
                  letterSpacing: 0.8,
                  color: "#f2dfc0",
                  textShadow: SUBTLE_SHADOW,
                }}
              >
                {props.story.location}
              </Text>
              <View
                style={{
                  width: 1,
                  height: 10,
                  backgroundColor: "rgba(245, 239, 230, 0.28)",
                }}
              />
            </If>
            <Text
              style={{
                fontSize: 11.5,
                letterSpacing: 0.8,
                color: "rgba(214, 224, 235, 0.78)",
                textShadow: SUBTLE_SHADOW,
              }}
            >
              {props.story.title || `${props.story.turn}턴`}
            </Text>
          </View>

          <If when={!textOnly()}>
            <View
              class="flex-1"
              style={{ minHeight: compact() ? 168 : 185 }}
            />
          </If>

          <If when={latestBlock() !== null}>
            <View
              class="w-full"
              style={{
                gap: compact() ? 7 : 9,
                paddingTop: compact() ? 12 : 14,
              }}
            >
              <View
                class="mb-1 w-full"
                style={{
                  height: 1,
                  backgroundImage:
                    "linear-gradient(90deg, rgba(232, 184, 120, 0.55) 0%, rgba(245, 239, 230, 0.16) 52%, transparent 100%)",
                }}
              />

              <If when={props.story.speaker.trim().length > 0}>
                <View class="flex-row items-center gap-2">
                  <View
                    style={{
                      width: 16,
                      height: 1,
                      backgroundColor: "rgba(230, 184, 124, 0.85)",
                    }}
                  />
                  <Text
                    class="font-semibold"
                    style={{
                      fontSize: 12,
                      letterSpacing: 1.8,
                      color: "#e6b87c",
                      textShadow: SUBTLE_SHADOW,
                    }}
                  >
                    {props.story.speaker}
                  </Text>
                </View>
              </If>

              <If when={activeParagraph().length > 0}>
                <View class="w-full" style={{ maxWidth: 560 }}>
                  <ProseMarkdown
                    markdown={activeParagraph()}
                    typography={typography()}
                    color="#faf5ec"
                    textShadow={DIALOGUE_SHADOW}
                    gap={8}
                  />
                </View>
              </If>

              <If when={paragraphs().length > 1}>
                <View class="w-full flex-row flex-wrap items-center justify-between gap-2 pt-2">
                  <View class="flex-row items-center gap-1.5">
                    <Each of={dotIndices()} key={(idx) => idx}>
                      {(idx) => {
                        const active = () => idx() === currentIndex();
                        return (
                          <Button
                            onPress={() => stepTo(idx())}
                            accessibilityLabel={`${idx() + 1}번째 문단`}
                            selected={active()}
                            class="items-center justify-center rounded-full px-0.5"
                            style={{ minHeight: 24 }}
                            focusVisibleStyle={{
                              outlineWidth: 2,
                              outlineOffset: 1,
                              outlineColor: "#f0c98d",
                            }}
                          >
                            <View
                              class="rounded-full"
                              style={{
                                height: 4,
                                width: active() ? 18 : 6,
                                backgroundColor: active()
                                  ? "#e6b87c"
                                  : "rgba(245, 239, 230, 0.28)",
                              }}
                            />
                          </Button>
                        );
                      }}
                    </Each>
                    <Text
                      class="pl-1 text-xs font-medium"
                      style={{
                        color: "rgba(245, 239, 230, 0.65)",
                        fontVariant: ["tabular-nums"],
                      }}
                    >
                      {`${currentIndex() + 1} / ${paragraphs().length}`}
                    </Text>
                  </View>

                  <View class="flex-row items-center gap-1.5">
                    <CinemaStepButton
                      label="‹ 이전 문단"
                      accessibilityLabel="이전 문단"
                      disabled={currentIndex() <= 0}
                      onPress={() => stepTo(currentIndex() - 1)}
                    />
                    <CinemaStepButton
                      label="다음 문단 ›"
                      accessibilityLabel="다음 문단"
                      disabled={currentIndex() + 1 >= paragraphs().length}
                      onPress={() => stepTo(currentIndex() + 1)}
                    />
                  </View>
                </View>
              </If>
            </View>
          </If>
        </View>
      </View>

      <If when={(latestBlock()?.media.length ?? 0) > 0}>
        <View class="w-full gap-2.5">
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

      <View class="w-full flex-row flex-wrap items-center justify-between gap-2">
        <SecondaryButton
          label="이전 장면 보기 / 접기"
          expanded={backlog()}
          onPress={() => backlog.update((open) => !open)}
        />
        <If when={previousCount() > 0}>
          <Text
            class="text-xs text-muted-foreground"
            style={{ fontVariant: ["tabular-nums"] }}
          >
            {backlog()
              ? "이전 장면 펼쳐짐"
              : `이전 장면 ${previousCount()}개`}
          </Text>
        </If>
      </View>

      <If when={backlog()}>
        <View class="w-full gap-3 pt-1">
          <NarrationBlocks
            story={props.story}
            layout={props.layout}
            mode="reader"
            onToggleMedia={props.onToggleMedia}
          />
        </View>
      </If>
    </View>
  );
}
