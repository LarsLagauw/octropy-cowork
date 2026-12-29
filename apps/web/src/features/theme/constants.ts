import { DEFAULT_THEMES } from './themes';

type DefaultTheme = (typeof DEFAULT_THEMES)[number]['id'];

export const DEFAULT_LIGHT_THEME: DefaultTheme = 'Cowork Light';
export const DEFAULT_DARK_THEME: DefaultTheme = 'Cowork Dark';

export { DEFAULT_THEMES };
