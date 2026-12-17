import {
  computed,
  Image,
  platform,
  token,
  Text,
  View,
  type TextStyle,
} from "nsh";
import { Button, TextView } from "nsh/base";
import type { Block, Layout, Mode, Story } from "./state";

import { tablet } from "./tablet";
import bookFont from "./fonts/NotoSerifKR.woff2";
export { bookFont };

export interface TypographyMetrics {
  fontSize: number;
  lineHeight: number;
  fontFamily: string;
}

export interface StatToken {
  key: string;
  label: string;
  value: string;
  delta: string;
  sign: -1 | 0 | 1;
}

export const isTouchPlatform = () =>
  platform.idiom === "phone" || platform.idiom === "pad";

export const isTerminalPlatform = () => platform.idiom === "terminal";

export function clampStep(value: number): number {
  return Math.max(-1, Math.min(1, value));
}

export function getTypography(layout: Layout): TypographyMetrics {
  const sizeStep = clampStep(layout.size);
  const leadingStep = clampStep(layout.leading);
  const baseSize = layout.mode === "chat" ? 16 : 18;
  const fontSize = baseSize + 2 * sizeStep + (tablet() ? 4 : 0);
  const lineHeight = Math.round(fontSize * (1.75 + 0.24 * leadingStep));
  const useSerif =
    layout.font === 1 || (layout.font === 0 && layout.mode === "reader");
  const fontFamily = useSerif ? bookFont : "sans-serif";
  return { fontSize, lineHeight, fontFamily };
}

export function splitParagraphs(text: string): string[] {
  return text
    .split(/\n\s*\n+/)
    .map((part) => part.trim())
    .filter((part) => part.length > 0);
}

export function stripSpeakerPrefix(text: string, speaker: string): string {
  const cleanSpeaker = speaker.trim();
  if (!cleanSpeaker) return text;
  const prefix = `${cleanSpeaker}:`;
  if (text.startsWith(prefix)) {
    return text.slice(prefix.length).trimStart();
  }
  const fullWidthPrefix = `${cleanSpeaker}：`;
  if (text.startsWith(fullWidthPrefix)) {
    return text.slice(fullWidthPrefix.length).trimStart();
  }
  return text;
}

export function parseStats(raw: string): StatToken[] {
  const trimmed = raw.trim();
  if (!trimmed) return [];
  const parts = trimmed
    .split(/\s*[·|,]\s*|\s{2,}/)
    .map((segment) => segment.trim())
    .filter((segment) => segment.length > 0);
  return parts.map((segment, index) => {
    const match = segment.match(/^(.+?)\s+(-?\d+)(?:\s*\(([+-]\d+)\))?$/);
    if (!match) {
      return {
        key: `${index}-${segment}`,
        label: segment,
        value: "",
        delta: "",
        sign: 0,
      };
    }
    const delta = match[3] ?? "";
    const deltaNum = delta ? Number(delta) : 0;
    const sign: -1 | 0 | 1 = deltaNum > 0 ? 1 : deltaNum < 0 ? -1 : 0;
    return {
      key: `${index}-${match[1]}`,
      label: match[1].replace(/[:：]\s*$/, ""),
      value: match[2],
      delta: delta ? `(${delta})` : "",
      sign,
    };
  });
}

export function formatRisk(
  raw: string,
): { label: string; level: "low" | "medium" | "high" } | null {
  const normalized = raw.trim().toLowerCase();
  if (!normalized || normalized === "none" || normalized === "safe")
    return null;
  if (
    normalized === "high" ||
    normalized === "danger" ||
    normalized === "높음" ||
    normalized.includes("높")
  ) {
    return {
      label: normalized.includes("위험") ? raw.trim() : "위험 높음",
      level: "high",
    };
  }
  if (
    normalized === "medium" ||
    normalized === "moderate" ||
    normalized === "mid" ||
    normalized === "보통" ||
    normalized.includes("보통") ||
    normalized.includes("중간")
  ) {
    return {
      label: normalized.includes("위험") ? raw.trim() : "위험 보통",
      level: "medium",
    };
  }
  if (
    normalized === "low" ||
    normalized === "낮음" ||
    normalized.includes("낮")
  ) {
    return {
      label: normalized.includes("위험") ? raw.trim() : "위험 낮음",
      level: "low",
    };
  }
  return { label: raw.trim(), level: "low" };
}

export function CompactGhostButton(props: {
  label: string;
  onPress: () => void;
  disabled?: boolean;
  expanded?: boolean;
  accessibilityLabel?: string;
  class?: string;
}) {
  const minHeight = isTouchPlatform() ? 38 : 30;
  return (
    <Button
      onPress={props.onPress}
      disabled={props.disabled}
      expanded={props.expanded}
      accessibilityLabel={props.accessibilityLabel}
      class={`items-center justify-center rounded-(--radius) px-2.5 py-1 hover:bg-accent/70 active:bg-accent focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring disabled:opacity-45 ${props.class ?? ""}`}
      style={{ minHeight }}
    >
      <Text
        class="font-medium text-muted-foreground"
        style={{ fontSize: tablet() ? 15 : 12 }}
      >
        {props.label}
      </Text>
    </Button>
  );
}

export function FolioStatusRow(props: { story: Story }) {
  const place = computed(() => {
    const loc = props.story.location.trim();
    return loc ? `${props.story.turn}턴 · ${loc}` : `${props.story.turn}턴`;
  });
  const tokens = computed(() => parseStats(props.story.stats));
  const showStats = computed(
    () => props.story.play !== "chat" && tokens().length > 0,
  );

  return (
    <View class="w-full flex-row flex-wrap items-center gap-3 pb-0.5">
      <Text
        class="text-xs font-semibold text-muted-foreground"
        style={{ letterSpacing: 0.4, fontVariant: ["tabular-nums"] }}
      >
        {place()}
      </Text>
      <View class="h-[1px] min-w-[16px] flex-1 bg-border/60" />
      <If when={showStats()}>
        <View class="flex-row flex-wrap items-center gap-3">
          <Each of={tokens()} key={(item) => item.key}>
            {(item) => (
              <View class="flex-row items-baseline gap-1">
                <Text class="text-xs text-muted-foreground">
                  {item().label}
                </Text>
                <If when={item().value.length > 0}>
                  <Text
                    class="text-xs font-semibold text-foreground"
                    style={{ fontVariant: ["tabular-nums"] }}
                  >
                    {item().value}
                  </Text>
                </If>
                <If when={item().delta.length > 0}>
                  <Text
                    class="text-xs font-medium"
                    classList={{
                      "text-primary": item().sign > 0,
                      "text-destructive": item().sign < 0,
                      "text-muted-foreground": item().sign === 0,
                    }}
                    style={{ fontVariant: ["tabular-nums"] }}
                  >
                    {item().delta}
                  </Text>
                </If>
              </View>
            )}
          </Each>
        </View>
      </If>
    </View>
  );
}

export function PlayerEchoBar(props: { text: string; chatStyle?: boolean }) {
  return (
    <View
      class="gap-2 pb-4"
      classList={{ "self-end items-end max-w-[88%]": !!props.chatStyle }}
    >
      <If when={props.chatStyle}>
        <Text class="text-muted-foreground font-medium">나</Text>
      </If>
      <Text
        class={
          props.chatStyle ? "text-primary text-right" : "text-muted-foreground"
        }
        style={{
          fontFamily: props.chatStyle ? "sans-serif" : bookFont,
          fontSize: tablet() ? 20 : 16,
          lineHeight: tablet() ? 34 : 28,
        }}
      >
        {props.text}
      </Text>
    </View>
  );
}

export function MediaCueView(props: {
  src: string;
  alt: string;
  hidden: boolean;
  canToggle: boolean;
  onToggle: () => void;
}) {
  return (
    <View class="w-full gap-2">
      <If when={!props.hidden && props.src.trim().length > 0}>
        <View class="w-full overflow-hidden">
          <Image
            src={props.src}
            accessibilityLabel={props.alt || "장면 삽화"}
            style={{ width: "100%", height: 240, objectFit: "cover" }}
          />
          <If when={props.alt.trim().length > 0}>
            <View class="border-t border-border/60 px-3 py-2">
              <Text class="text-xs text-muted-foreground">{props.alt}</Text>
            </View>
          </If>
        </View>
      </If>
      <If when={props.canToggle}>
        <View class="self-start">
          <CompactGhostButton
            label={props.hidden ? "삽화 다시 보기" : "삽화 숨기기"}
            onPress={props.onToggle}
          />
        </View>
      </If>
    </View>
  );
}

export function ProseMarkdown(props: {
  markdown: string;
  typography: TypographyMetrics;
  color?: string;
  textShadow?: string;
  gap?: number;
}) {
  const rootStyle = computed<TextStyle>(() => ({
    fontFamily: props.typography.fontFamily,
    fontSize: props.typography.fontSize,
    lineHeight: props.typography.lineHeight,
    gap: props.gap ?? 12,
    ...(props.color ? { color: props.color } : {}),
    ...(props.textShadow ? { textShadow: props.textShadow } : {}),
  }));

  return (
    <TextView
      markdown={props.markdown}
      selectable
      classes={{ root: props.color ? undefined : "text-foreground" }}
      styles={{ root: rootStyle() }}
    />
  );
}

type NarrationProps = {
  story: Story;
  layout: Layout;
  mode: Mode;
  onToggleMedia: (blockId: string, paragraph: number) => void;
};

export function NarrationRow(
  props: NarrationProps & { item: () => Block; index: () => number },
) {
  const typography = computed(() => getTypography(props.layout));
  const block = props.item;
  const index = props.index;
  const isLatest = () => index() + 1 === props.story.history.length;
  const isChat = () => props.mode === "chat";
  const body = () =>
    props.mode === "reader" && !block().id && !block().media.length
      ? block()
          .text.replace(/^# 오프닝\s*\n/, "")
          .trimStart()
      : block().text;
  const paragraphs = computed(() => splitParagraphs(body()));
  const chatText = (text: string) =>
    stripSpeakerPrefix(text, props.story.speaker);
  const dialogue = (text: string) =>
    text !== chatText(text) || /^[“「『"]/.test(text);
  const message = (text: string) => (isChat() ? chatText(text) : text);
  const chatNarration = computed(() => isChat() && paragraphs().some(dialogue));
  const hasMedia = () => block().media.length > 0;
  const trailingMedia = computed(() => {
    const count = paragraphs().length;
    return block().media.filter((cue) => cue.paragraph >= count);
  });

  return (
    <View class="w-full gap-3">
      <If when={block().player.trim().length > 0}>
        <PlayerEchoBar text={block().player} chatStyle={isChat()} />
      </If>

      <View class="w-full">
        <View class="w-full gap-2.5">
          <If when={isChat() && props.story.speaker.trim().length > 0}>
            <Text class="text-[15px] font-medium text-muted-foreground">
              {props.story.speaker}
            </Text>
          </If>

          <If
            when={hasMedia() || chatNarration()}
            else={
              <ProseMarkdown
                markdown={message(body())}
                typography={typography()}
              />
            }
          >
            <View class="w-full gap-3">
              <Each of={paragraphs()} key="index">
                {(paragraph, pIndex) => {
                  const matchingCues = computed(() =>
                    block().media.filter((cue) => cue.paragraph === pIndex()),
                  );
                  return (
                    <View class="w-full gap-3">
                      <ProseMarkdown
                        markdown={message(paragraph())}
                        color={
                          chatNarration() && !dialogue(paragraph())
                            ? token("muted-foreground")
                            : undefined
                        }
                        typography={typography()}
                      />
                      <Each
                        of={matchingCues()}
                        key={(cue, cIdx) =>
                          `${cue.paragraph}-${cIdx}-${cue.src}`
                        }
                      >
                        {(cue) => (
                          <MediaCueView
                            src={cue().src}
                            alt={cue().alt}
                            hidden={cue().hidden}
                            canToggle={isLatest() && !props.story.busy}
                            onToggle={() =>
                              props.onToggleMedia(block().id, cue().paragraph)
                            }
                          />
                        )}
                      </Each>
                    </View>
                  );
                }}
              </Each>

              <Each
                of={trailingMedia()}
                key={(cue, cIdx) => `tail-${cue.paragraph}-${cIdx}-${cue.src}`}
              >
                {(cue) => (
                  <MediaCueView
                    src={cue().src}
                    alt={cue().alt}
                    hidden={cue().hidden}
                    canToggle={isLatest() && !props.story.busy}
                    onToggle={() =>
                      props.onToggleMedia(block().id, cue().paragraph)
                    }
                  />
                )}
              </Each>
            </View>
          </If>
        </View>
      </View>
    </View>
  );
}
