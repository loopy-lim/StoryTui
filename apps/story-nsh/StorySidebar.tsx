import { computed, Image, Scroll, Text, View } from "nsh";
import { Button } from "nsh/base";
import type { Pack, Story } from "./state";
import { isTouchPlatform } from "./StoryShared";

export function ConversationSidebar(props: {
  packs: Pack[];
  story: Story;
  hasDraft: boolean;
  compactDrawer?: boolean;
  onSelectPack: (packId: string) => void;
  onSelectRoom: (packId: string, roomId: string) => void;
  onCloseDrawer?: () => void;
}) {
  const sortedPacks = computed(() => {
    const currentId = props.story.id;
    return [...props.packs].sort((a, b) => {
      const aSelected = a.id === currentId ? 0 : 1;
      const bSelected = b.id === currentId ? 0 : 1;
      return aSelected - bSelected;
    });
  });

  const isRoomActive = (roomId: string) => {
    const activeRoom = props.story.room;
    return activeRoom === roomId || activeRoom === `room:${roomId}`;
  };

  const locked = () => props.story.busy || props.hasDraft;
  const rowMinH = isTouchPlatform() ? 48 : 44;

  return (
    <Scroll
      class={
        props.compactDrawer
          ? "w-full flex-1 bg-muted"
          : "w-[210px] shrink-0 border-r border-border bg-muted"
      }
    >
      <View class="w-full gap-1.5 p-3">
        <View class="flex-row items-center justify-between px-2 py-2">
          <Text
            role="header"
            class="text-xl font-bold text-foreground"
            style={{ letterSpacing: -0.6 }}
          >
            대화
          </Text>
          <If when={!!props.compactDrawer && !!props.onCloseDrawer}>
            <Button
              onPress={() => props.onCloseDrawer?.()}
              accessibilityLabel="대화 목록 닫기"
              class="rounded-(--radius) px-2.5 py-1.5 hover:bg-accent active:bg-accent focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
            >
              <Text class="text-xs font-medium text-primary">닫기</Text>
            </Button>
          </If>
        </View>

        <Each of={sortedPacks()} key={(pack) => pack.id}>
          {(pack) => {
            const selected = () => pack().id === props.story.id;
            const initial = () => pack().title.trim().slice(0, 1) || "·";

            return (
              <View class="w-full gap-1">
                <Button
                  disabled={selected() || locked()}
                  selected={selected()}
                  onPress={() => {
                    props.onSelectPack(pack().id);
                    props.onCloseDrawer?.();
                  }}
                  class="w-full flex-row items-center gap-2.5 rounded-xl px-2.5 py-2 hover:bg-primary/10 active:bg-primary/15 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring disabled:opacity-100"
                  classList={{
                    "bg-card border border-border/60": selected(),
                  }}
                  style={{ minHeight: rowMinH }}
                >
                  <If
                    when={pack().cover.trim().length > 0}
                    else={
                      <View
                        class="shrink-0 items-center justify-center rounded-full bg-secondary"
                        style={{ width: 38, height: 38 }}
                      >
                        <Text class="text-sm font-semibold text-secondary-foreground">
                          {initial()}
                        </Text>
                      </View>
                    }
                  >
                    <Image
                      src={pack().cover}
                      accessibilityLabel={pack().title}
                      class="shrink-0 rounded-full"
                      style={{ width: 38, height: 38, objectFit: "cover" }}
                    />
                  </If>

                  <View class="min-w-0 flex-1 items-start gap-0.5">
                    <Text
                      class="line-clamp-1 text-sm font-medium text-foreground"
                      classList={{
                        "font-semibold": selected(),
                        "opacity-55": !selected() && locked(),
                      }}
                    >
                      {pack().title}
                    </Text>
                    <If when={pack().author.trim().length > 0 && !selected()}>
                      <Text
                        class="line-clamp-1 text-xs text-muted-foreground"
                      >
                        {pack().author}
                      </Text>
                    </If>
                  </View>
                </Button>

                <If when={selected() && pack().rooms.length > 0}>
                  <View class="w-full gap-0.5 pl-4">
                    <Each of={pack().rooms} key={(room) => room.id}>
                      {(room) => {
                        const here = () => isRoomActive(room().id);
                        return (
                          <Button
                            disabled={here() || locked()}
                            selected={here()}
                            onPress={() => {
                              props.onSelectRoom(pack().id, room().id);
                              props.onCloseDrawer?.();
                            }}
                            class="w-full flex-row items-center justify-between gap-2 rounded-lg px-2.5 py-2 hover:bg-primary/10 active:bg-primary/15 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
                            style={{ minHeight: isTouchPlatform() ? 40 : 34 }}
                          >
                            <Text
                              class="min-w-0 flex-1 line-clamp-1 text-sm"
                              classList={{
                                "font-medium text-primary": here(),
                                "text-muted-foreground": !here(),
                                "opacity-55": !here() && locked(),
                              }}
                            >
                              {room().name}
                            </Text>
                            <If when={room().scene}>
                              <Text
                                class="text-[11px] text-muted-foreground"
                                style={{ fontVariant: ["tabular-nums"] }}
                              >
                                {room().scene}
                              </Text>
                            </If>
                          </Button>
                        );
                      }}
                    </Each>
                  </View>
                </If>
              </View>
            );
          }}
        </Each>
      </View>
    </Scroll>
  );
}
