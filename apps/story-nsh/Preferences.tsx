import { Scroll, signal, Text, View, windowSize } from "nsh";
import { Button } from "nsh/base";
import { tablet } from "./tablet";

/// `current`, when given, is the live value (a shared signal): the row and
/// the highlighted option follow it, so an edit elsewhere shows here too.
export function select<T>(
  label: string,
  items: [T, string][],
  initial: T,
  change: (v: T) => void,
  current?: () => T,
) {
  const own = signal(initial),
    open = signal(false);
  const chosen = () => (current ? current() : own());
  return (
    <View class="border-b border-border">
      <Button
        accessibilityLabel={label}
        expanded={open()}
        onPress={() => open.update((x) => !x)}
        class="flex-row items-center justify-between gap-4 hover:bg-muted"
        style={{ minHeight: tablet() ? 76 : 54 }}
      >
        <Text
          class="text-foreground flex-1"
          style={{ fontSize: tablet() ? 19 : 16 }}
        >
          {label}
        </Text>
        <Text
          class="text-muted-foreground"
          style={{ fontSize: tablet() ? 18 : 15 }}
        >
          {items.find(([v]) => v === chosen())?.[1] ?? "선택"}
        </Text>
        <Text class="text-muted-foreground text-lg">{open() ? "−" : "›"}</Text>
      </Button>
      <If when={open()}>
        <View class="gap-1 pb-3">
          {items.map(([v, l]) => (
            <Button
              accessibilityLabel={`${label} ${l}`}
              class="items-start px-4 py-3"
              classList={{ "border-l-2 border-primary": chosen() === v }}
              selected={chosen() === v}
              onPress={() => {
                own.set(v);
                change(v);
                open.set(false);
              }}
            >
              <Text
                class={
                  chosen() === v
                    ? "text-primary font-medium text-base"
                    : "text-muted-foreground text-base"
                }
              >
                {l}
              </Text>
            </Button>
          ))}
        </View>
      </If>
    </View>
  );
}
const sections = ["읽기 화면", "대화와 선택지", "모델과 생성", "데이터 관리"];
export function PreferenceNav(p: {
  index: () => number;
  change: (i: number) => void;
}) {
  const wide = () => windowSize().width >= 760;
  return (
    <Scroll
      horizontal={!wide()}
      class="bg-muted shrink-0"
      classList={{
        "border-r border-border": wide(),
        "border-b border-border": !wide(),
      }}
      style={wide() ? { width: tablet() ? 320 : 220 } : { height: 54 }}
    >
      <View classList={{ "flex-row": !wide(), "py-7": wide() }}>
        {sections.map((name, i) => (
          <Button
            selected={p.index() === i}
            class="items-start justify-center"
            classList={{
              "bg-primary/5": p.index() === i,
              "border-l-2 border-primary": wide() && p.index() === i,
              "border-b-2 border-primary": !wide() && p.index() === i,
            }}
            style={{
              paddingHorizontal: wide() ? 30 : 13,
              minHeight: wide() ? 66 : 52,
            }}
            onPress={() => p.change(i)}
          >
            <Text
              class={
                p.index() === i
                  ? "font-medium text-primary"
                  : "text-muted-foreground"
              }
              style={{ fontSize: tablet() ? 19 : 15 }}
            >
              {name}
            </Text>
          </Button>
        ))}
      </View>
    </Scroll>
  );
}
export function PreferenceTitle(p: { index: number }) {
  return (
    <Text
      role="header"
      class="text-foreground font-medium mt-3 mb-5"
      style={{ fontSize: tablet() ? 30 : 23 }}
    >
      {sections[p.index]}
    </Text>
  );
}
