import { computed, effect, mount, signal, Text, View } from "nsh";
import { applyTheme } from "./theme";
import { Window } from "nsh/desktop";
import { BackHandler } from "nsh/mobile";
import { Backend } from "src/native";
import { Library } from "./Library";
import { StoryScreen } from "./Story";
import { Panels } from "./Panels";
import type { Props, State } from "./state";

function App() {
  const snapshot = signal<State | null>(null);
  const panel = signal("");
  const draft = signal("");
  const request = signal("");
  let serial = 0;
  const controller: Props = {
    state: () => snapshot()!,
    draft,
    setDraft: draft.set,
    panel: panel.set,
    send(action, payload) {
      const story = action === "choice" ? snapshot()?.story : null;
      if (action === "choice" && story?.edit) {
        draft.set(story.choices.find((c) => c.id === payload)?.label ?? "");
        return;
      }
      if (
        action === "mode" &&
        (payload === "chat" ||
          payload === "reader" ||
          payload === "visual_novel")
      ) {
        snapshot.update((s) =>
          s?.story ? { ...s, layout: { ...s.layout, mode: payload } } : s,
        );
      }
      if (action === "back") {
        draft.set("");
        panel.set("");
      }
      request.set(JSON.stringify({ action, payload, serial: ++serial }));
    },
  };
  const palette = computed(
    () => {
      const s = snapshot();
      return s?.story && !panel() ? s.layout : null;
    },
    { equals: (a, b) => a?.mode === b?.mode && a?.light === b?.light },
  );
  effect(() => applyTheme(palette()));
  effect(() => {
    if (panel() === "menu") controller.send("slots");
  });
  effect(() =>
    BackHandler.on("press", () => {
      if (panel()) panel.set("");
      else if (snapshot()?.greetings)
        controller.send("greeting", { index: -1 });
      else if (snapshot()?.story) controller.send("back");
      else return false;
      return true;
    }),
  );
  return (
    <View
      style={{
        flex: 1,
        backgroundColor:
          palette()?.mode === "visual_novel" ? "#111419" : "#f6f5f0",
        paddingTop: "env(safe-area-inset-top)",
        paddingBottom: "env(safe-area-inset-bottom)",
        paddingLeft: "env(safe-area-inset-left)",
        paddingRight: "env(safe-area-inset-right)",
      }}
    >
      <Backend
        request={request()}
        onState={(e) => snapshot.set(JSON.parse(e.snapshot))}
      />
      <If
        when={snapshot()}
        else={
          <Text style={{ color: "#323846", padding: 24 }}>서재를 여는 중…</Text>
        }
      >
        <If when={snapshot()?.notice}>
          <View
            role="button"
            onPress={() => controller.send("dismiss")}
            class="bg-muted border-b border-border px-5 py-3"
          >
            <Text class="text-foreground">{snapshot()?.notice}　×</Text>
          </View>
        </If>
        <View style={{ flex: 1, display: panel() ? "none" : "flex" }}>
          <If when={snapshot()?.story} else={<Library {...controller} />}>
            <StoryScreen {...controller} />
          </If>
        </View>
        <If when={panel()}>
          <Panels {...controller} name={panel} />
        </If>
      </If>
    </View>
  );
}
mount(() => (
  <Window id="main" title="StoryTUI" defaultSize={{ width: 920, height: 800 }}>
    {App}
  </Window>
));
