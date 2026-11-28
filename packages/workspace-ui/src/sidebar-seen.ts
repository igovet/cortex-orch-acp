/** The sidebar's display-only extension, negotiated independently of the task protocol. */
export type SidebarMark = { row: string; code: string };
export type SidebarSnapshot = { initialized: boolean; marks: SidebarMark[] };
export type SidebarPort = {
  availability(): "pending" | "legacy" | "shared";
  read(projectId: string): Promise<SidebarSnapshot>;
  mark(projectId: string, marks: SidebarMark[], baseline?: SidebarMark[]): Promise<SidebarSnapshot>;
  watch(listener: (projectId?: string) => void): () => void;
};
export const SIDEBAR_LIMIT = 4096;
const CODE = /^[0-9a-f]{16}$/;

export function sidebarSnapshot(raw: unknown): SidebarSnapshot {
  const state = raw as Partial<SidebarSnapshot> | null;
  if (!state || typeof state.initialized !== "boolean" || !Array.isArray(state.marks) || state.marks.length > SIDEBAR_LIMIT
    || !state.marks.every(m => m && typeof m.row === "string" && /^[tsm]:[^\p{Cc}]+$/u.test(m.row)
      && [...m.row].length <= 130 && typeof m.code === "string" && CODE.test(m.code))) {
    throw new Error("Invalid sidebar state");
  }
  return { initialized: state.initialized, marks: state.marks };
}

export const markId = ({row, code}: SidebarMark) => `${row}\0${code}`;
