import type { ITheme } from '@xterm/xterm';
import type { ResolvedAppearance } from '../../appearance';
export function terminalTheme(appearance: ResolvedAppearance): ITheme {
  return appearance === 'dark' ? {
    background: '#181818', foreground: '#ededf0', cursor: '#ededf0', cursorAccent: '#181818', selectionBackground: '#45608080',
    black: '#56565d', red: '#f48787', green: '#96d59d', yellow: '#e5c280', blue: '#82adf0', magenta: '#cda0ed', cyan: '#89d0d5', white: '#d4d4dc',
    brightBlack: '#9898a0', brightRed: '#ffadab', brightGreen: '#b3e8b6', brightYellow: '#f5d99d', brightBlue: '#a6caff', brightMagenta: '#e1b7fa', brightCyan: '#ace5e7', brightWhite: '#ffffff',
  } : {
    background: '#ffffff', foreground: '#27272b', cursor: '#27272b', cursorAccent: '#ffffff', selectionBackground: '#94b8e680',
    black: '#27272b', red: '#a33232', green: '#39784b', yellow: '#89641f', blue: '#2c67ba', magenta: '#8451a6', cyan: '#267a85', white: '#a9a9b1',
    brightBlack: '#66666e', brightRed: '#be4141', brightGreen: '#3a8851', brightYellow: '#936e24', brightBlue: '#356fcc', brightMagenta: '#965cc0', brightCyan: '#28828d', brightWhite: '#ededf0',
  };
}
