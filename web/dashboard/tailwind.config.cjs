// Tailwind mirrors the design tokens in src/styles/design-tokens.css.
// Tokens are the source of truth: every value here reads a --var so a theme
// switch (light/dark) flows through utilities without duplicating colors.
//
// tok(name)   -> alpha-capable color from --<name>-rgb (opacity modifiers work:
//                bg-surface-2/50). Use for tokens whose alpha is not part of
//                the token itself.
// solid(name) -> composite token that already carries its own alpha
//                (--line = rgb(--line-rgb / --line-a)). Opacity modifiers are
//                NOT available on these; use the token pair instead.
const tok = (name) => `rgb(var(--${name}-rgb) / <alpha-value>)`;
const solid = (name) => `var(--${name})`;

module.exports = {
  content: ['./src/**/*.{html,svelte,ts}'],
  theme: {
    extend: {
      colors: {
        surface: {
          0: tok('surface-0'),
          1: tok('surface-1'),
          2: tok('surface-2'),
          3: tok('surface-3'),
          4: tok('surface-4'),
          // Token --text-background-soft: muted block/inset background.
          soft: solid('text-background-soft'),
        },
        line: {
          DEFAULT: solid('line'),
          soft: solid('line-soft'),
          strong: solid('line-strong'),
        },
        fg: { DEFAULT: tok('text'), muted: tok('text-muted'), faint: tok('text-faint') },
        accent: {
          DEFAULT: tok('accent'),
          hover: tok('accent-hover'),
          press: tok('accent-press'),
          soft: solid('accent-soft'),
        },
        onaccent: tok('on-accent'),
        ok: { DEFAULT: tok('ok'), strong: tok('ok-strong') },
        warn: { DEFAULT: tok('warn'), 400: tok('warn-400'), 600: tok('warn-600') },
        danger: { DEFAULT: tok('danger'), strong: tok('danger-strong') },
        info: tok('info'),
        scrim: solid('scrim'),
      },
      fontFamily: {
        sans: ['var(--font-ui)'],
        display: ['var(--font-display)'],
        mono: ['var(--font-mono)'],
      },
      fontSize: {
        '2xs': ['var(--text-2xs)', 'var(--leading-2xs)'],
        xs: ['var(--text-xs)', 'var(--leading-xs)'],
        sm: ['var(--text-sm)', 'var(--leading-sm)'],
        base: ['var(--text-md)', 'var(--leading-md)'],
        lg: ['var(--text-lg)', 'var(--leading-lg)'],
        xl: ['var(--text-xl)', 'var(--leading-xl)'],
        '2xl': ['var(--text-2xl)', 'var(--leading-2xl)'],
        '3xl': ['var(--text-3xl)', 'var(--leading-3xl)'],
        hero: ['var(--text-hero)', 'var(--leading-hero)'],
        lead: ['var(--text-lead)', 'var(--leading-lead)'],
      },
      letterSpacing: {
        kicker: 'var(--kicker-tracking)',
        label: 'var(--label-tracking)',
      },
      spacing: {
        0: 'var(--space-0)',
        1: 'var(--space-1)',
        2: 'var(--space-2)',
        3: 'var(--space-3)',
        4: 'var(--space-4)',
        5: 'var(--space-5)',
        6: 'var(--space-6)',
        7: 'var(--space-7)',
        8: 'var(--space-8)',
        9: 'var(--space-9)',
        10: 'var(--space-10)',
        11: 'var(--space-11)',
        12: 'var(--space-12)',
        13: 'var(--space-13)',
        14: 'var(--space-14)',
        15: 'var(--space-15)',
        16: 'var(--space-16)',
      },
      borderRadius: {
        xs: 'var(--radius-xs)',
        sm: 'var(--radius-sm)',
        DEFAULT: 'var(--radius-md)',
        md: 'var(--radius-md)',
        lg: 'var(--radius-lg)',
        xl: 'var(--radius-xl)',
        '2xl': 'var(--radius-2xl)',
        control: 'var(--radius-control)',
        pill: 'var(--radius-pill)',
      },
      height: {
        'control-xs': 'var(--control-h-xs)',
        'control-sm': 'var(--control-h-sm)',
        'control-md': 'var(--control-h-md)',
        control: 'var(--control-h)',
        'control-lg': 'var(--control-h-lg)',
        topbar: 'var(--topbar-h)',
      },
      width: {
        rail: 'var(--rail-w)',
        'rail-md': 'var(--rail-w-md)',
        'rail-collapsed': 'var(--rail-w-collapsed)',
      },
      maxWidth: { board: 'var(--board-max)', prose: '62ch' },
      minHeight: {
        tap: 'var(--tap-min)',
        control: 'var(--control-h)',
        'control-sm': 'var(--control-h-sm)',
        'control-md': 'var(--control-h-md)',
        'control-lg': 'var(--control-h-lg)',
      },
      minWidth: { tap: 'var(--tap-min)' },
      screens: {
        sheet: '768px',
        rail: '1280px',
      },
      boxShadow: {
        1: 'var(--shadow-1)',
        2: 'var(--shadow-2)',
        3: 'var(--shadow-3)',
        focus: 'var(--focus-ring)',
      },
      zIndex: {
        nav: 'var(--z-nav)',
        dropdown: 'var(--z-dropdown)',
        modal: 'var(--z-modal)',
        'modal-top': 'var(--z-modal-top)',
        overlay: 'var(--z-overlay)',
        confirm: 'var(--z-confirm)',
        toast: 'var(--z-toast)',
        sheet: 'var(--z-sheet)',
      },
      transitionDuration: {
        micro: 'var(--dur-micro)',
        fast: 'var(--dur-fast)',
        base: 'var(--dur-base)',
        slow: 'var(--dur-slow)',
      },
      transitionTimingFunction: { DEFAULT: 'var(--ease)' },
    },
  },
  plugins: [],
};
