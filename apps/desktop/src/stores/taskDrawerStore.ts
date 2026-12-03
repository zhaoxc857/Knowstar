import { create } from "zustand";

interface TaskDrawerState {
  isOpen: boolean;
  selectedTaskId: string | null;
  openDrawer: (taskId?: string | null) => void;
  closeDrawer: () => void;
  selectTask: (taskId: string | null) => void;
}

export const useTaskDrawerStore = create<TaskDrawerState>((set) => ({
  isOpen: false,
  selectedTaskId: null,
  openDrawer: (taskId) =>
    set((state) => ({
      isOpen: true,
      selectedTaskId: taskId !== undefined ? taskId : state.selectedTaskId,
    })),
  closeDrawer: () => set({ isOpen: false }),
  selectTask: (taskId) => set({ selectedTaskId: taskId }),
}));
