declare module '@highlightjs/cdn-assets/highlight.min.js' {
  const hljs: {
    highlight(code: string, options?: Record<string, unknown>): { value: string };
    highlightAuto(code: string, languageSubset?: string[]): { value: string };
    getLanguage(name: string): unknown;
  };
  export default hljs;
}
