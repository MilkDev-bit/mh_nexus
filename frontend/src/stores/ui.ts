import { create } from 'zustand';

export type Theme = 'dark' | 'light' | 'contrast';
export type Density = 'comfortable' | 'compact';

interface UiState {
  theme: Theme;
  density: Density;
  setTheme: (t: Theme) => void;
  setDensity: (d: Density) => void;
}

const stored = (localStorage.getItem('mh.ui.theme') ?? 'dark') as Theme;

export const useUi = create<UiState>((set) => ({
  theme: ['dark', 'light', 'contrast'].includes(stored) ? stored : 'dark',
  density: 'comfortable',
  setTheme: (theme) => {
    localStorage.setItem('mh.ui.theme', theme);
    document.documentElement.dataset.theme = theme;
    set({ theme });
  },
  setDensity: (density) => {
    document.documentElement.dataset.density = density;
    set({ density });
  },
}));
