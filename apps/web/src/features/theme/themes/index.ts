import type { ThemeV3 } from '../types/themeTypes';
import { decepticonTheme } from './decepticon';
import { emberTheme } from './ember';
import { floraTheme } from './flora';
import { lapisTheme } from './lapis';
import { coworkDarkTheme } from './cowork-dark';
import { coworkGruvboxTheme } from './cowork-gruvbox';
import { coworkLightTheme } from './cowork-light';
import { moonTheme } from './moon';
import { paperTheme } from './paper';
import { rainTheme } from './rain';
import { satsumaTheme } from './satsuma';
import { spiritTheme } from './spirit';
import { voidTheme } from './void';

// Ordered for the theme picker: dark themes first (led by Cowork Dark), then
// light themes (led by Cowork Light).
export const DEFAULT_THEMES = [
  coworkDarkTheme,
  coworkGruvboxTheme,
  voidTheme,
  emberTheme,
  spiritTheme,
  moonTheme,
  rainTheme,
  coworkLightTheme,
  satsumaTheme,
  lapisTheme,
  floraTheme,
  paperTheme,
  decepticonTheme,
] satisfies ThemeV3[];
