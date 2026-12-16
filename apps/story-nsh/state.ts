export type Mode = "reader" | "chat" | "visual_novel";
export type Layout = {
  mode: Mode;
  size: number;
  leading: number;
  font: number;
  light: number;
};
export type Room = {
  id: string;
  name: string;
  scene: string;
  saved: number;
  default: boolean;
};
export type Pack = {
  id: string;
  title: string;
  cover: string;
  backdrop: string;
  author: string;
  description: string;
  tags: string[];
  favorite: boolean;
  folder: string;
  rooms: Room[];
};
export type Block = {
  id: string;
  turn: number;
  player: string;
  text: string;
  media: { src: string; paragraph: number; hidden: boolean; alt: string }[];
};
export type Story = {
  id: string;
  room: string;
  title: string;
  speaker: string;
  location: string;
  turn: number;
  portrait: string;
  background: string;
  history: Block[];
  choices: { id: string; label: string; hint: string; risk: string }[];
  stats: string;
  preview: string;
  busy: boolean;
  undo: boolean;
  panels: string[];
  play: "chat" | "novel" | "mixed";
  edit: boolean;
};
export type State = {
  packs: Pack[];
  loading: boolean;
  first: boolean;
  layout: Layout;
  roomOnly: boolean;
  story: Story | null;
  notice: string;
  greetings: string[] | null;
  newRoom: boolean;
  settings: Record<string, any>;
};
export type Props = {
  state: () => State;
  send: (action: string, payload?: unknown) => void;
  panel: (name: string) => void;
  draft: () => string;
  setDraft: (s: string) => void;
};
