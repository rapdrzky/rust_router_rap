// The design system lives with the dashboard app: reuse its theme so both
// surfaces read the same tokens, and scan only this app's sources.
module.exports = {
  ...require('../dashboard/tailwind.config.cjs'),
  content: ['./src/**/*.{html,svelte,ts}'],
};
