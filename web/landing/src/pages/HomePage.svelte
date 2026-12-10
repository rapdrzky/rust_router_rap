<script lang="ts">
  import { onMount } from 'svelte';

  type Lang = 'rust' | 'python';

  let lang = $state<Lang>('rust');
  let card: HTMLDivElement | undefined = $state();
  const snippets: Record<Lang, { label: string; code: string }> = {
    rust: {
      label: 'Rust',
      code: `use async_openai::{
    config::OpenAIConfig,
    types::chat::{
        ChatCompletionRequestUserMessage, CreateChatCompletionRequestArgs,
    },
    Client,
};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = Client::with_config(
        OpenAIConfig::new()
            .with_api_base("https://router.rapzky.dev/v1")
            .with_api_key("rr_your_api_key"),
    );
    let request = CreateChatCompletionRequestArgs::default()
        .model("rapstrong-v1.0-flash:jailbreak")
        .messages([ChatCompletionRequestUserMessage::from("Hi, Rap").into()])
        .build()?;
    let response = client.chat().create(request).await?;
    println!("{}", response.choices[0].message.content.unwrap_or_default());

    Ok(())
}`,
    },
    python: {
      label: 'Python',
      code: `from openai import OpenAI

client = OpenAI(
    base_url="https://router.rapzky.dev/v1",
    api_key="rr_your_api_key",
)
response = client.chat.completions.create(
    model="rapstrong-v1.0-flash:jailbreak",
    messages=[{"role": "user", "content": "Hi, Rap"}],
)
print(response.choices[0].message.content)`,
    },
  };

  function pick(next: Lang) {
    lang = next;
  }

  onMount(() => {
    const el = card;
    if (!el) return;
    if (!window.matchMedia('(hover: hover) and (pointer: fine)').matches) return;
    if (window.matchMedia('(prefers-reduced-motion: reduce)').matches) return;

    let frame = 0;
    let x = 0;
    let y = 0;

    const flush = () => {
      frame = 0;
      el.style.setProperty('--mx', `${x}px`);
      el.style.setProperty('--my', `${y}px`);
    };
    const move = (event: PointerEvent) => {
      const rect = el.getBoundingClientRect();
      x = event.clientX - rect.left;
      y = event.clientY - rect.top;
      if (!frame) frame = requestAnimationFrame(flush);
    };
    const leave = () => {
      el.style.setProperty('--mx', '-400px');
      el.style.setProperty('--my', '-400px');
    };

    el.addEventListener('pointermove', move, { passive: true });
    el.addEventListener('pointerleave', leave);
    return () => {
      cancelAnimationFrame(frame);
      el.removeEventListener('pointermove', move);
      el.removeEventListener('pointerleave', leave);
    };
  });
</script>

<section class="wrap hero">
  <div class="hero-copy">
    <h1 class="hero-title">
      <span>Faster Upstream</span>
      <span class="accent">Faster Response</span>
    </h1>
    <p class="hero-lede">
      One OpenAI-compatible endpoint for all your providers. Route, fall back,
      and account for every request without changing your client.
    </p>
    <div class="hero-cta">
      <div class="hero-actions">
        <a
          class="btn btn-solid btn-lg"
          href="https://t.me/raproutercommunity"
          target="_blank"
          rel="noopener">Open Community</a>
      </div>
    </div>
  </div>
  <div class="codecard" bind:this={card}>
    <div class="codecard-head">
      <span class="code-dot" aria-hidden="true"></span>
      <div class="code-tabs" role="tablist" aria-label="Integration examples">
        {#each Object.entries(snippets) as [id, item] (id)}
          <button
            class="code-tab"
            class:on={lang === id}
            type="button"
            role="tab"
            aria-selected={lang === id}
            onclick={() => pick(id as Lang)}>{item.label}</button>
        {/each}
      </div>
      <span class="code-note">Quickstart</span>
    </div>

    {#if lang === 'rust'}
      <pre class="codeblock"><code><span class="tok-key">use</span> async_openai::&#123;
    config::OpenAIConfig,
    types::chat::&#123;
        ChatCompletionRequestUserMessage, CreateChatCompletionRequestArgs,
    &#125;,
    Client,
&#125;;

#[tokio::main]
<span class="tok-key">async fn</span> <span class="tok-fn">main</span>() -&gt; Result&lt;(), Box&lt;dyn std::error::Error&gt;&gt; &#123;
    <span class="tok-key">let</span> client = Client::<span class="tok-fn">with_config</span>(
        OpenAIConfig::<span class="tok-fn">new</span>()
            .<span class="tok-fn">with_api_base</span>(<span class="tok-str">"https://router.rapzky.dev/v1"</span>)
            .<span class="tok-fn">with_api_key</span>(<span class="tok-str">"rr_your_api_key"</span>),
    );
    <span class="tok-key">let</span> request = CreateChatCompletionRequestArgs::<span class="tok-fn">default</span>()
        .<span class="tok-fn">model</span>(<span class="tok-str">"rapstrong-v1.0-flash:jailbreak"</span>)
        .<span class="tok-fn">messages</span>([ChatCompletionRequestUserMessage::<span class="tok-fn">from</span>(<span class="tok-str">"Hi, Rap"</span>).<span class="tok-fn">into</span>()])
        .<span class="tok-fn">build</span>()?;
    <span class="tok-key">let</span> response = client.chat().<span class="tok-fn">create</span>(request).<span class="tok-fn">await</span>?;
    <span class="tok-fn">println</span>!(&quot;&#123;&#125;&quot;, response.choices&#91;0&#93;.message.content.unwrap_or_default());

    <span class="tok-fn">Ok</span>(())
&#125;</code></pre>
    {:else if lang === 'python'}
      <pre class="codeblock"><code><span class="tok-key">from</span> openai <span class="tok-key">import</span> OpenAI

client = OpenAI(
    base_url=<span class="tok-str">"https://router.rapzky.dev/v1"</span>,
    api_key=<span class="tok-str">"rr_your_api_key"</span>,
)
response = client.chat.completions.<span class="tok-fn">create</span>(
    model=<span class="tok-str">"rapstrong-v1.0-flash:jailbreak"</span>,
    messages=[&#123;<span class="tok-str">"role"</span>: <span class="tok-str">"user"</span>, <span class="tok-str">"content"</span>: <span class="tok-str">"Hi, Rap"</span>&#125;],
)
<span class="tok-fn">print</span>(response.choices&#91;0&#93;.message.content)</code></pre>
    {/if}

    <div class="codefoot">
      Need a Key? <a href="https://t.me/raproutercommunity" target="_blank" rel="noopener">Get your Key Here →</a>
    </div>
  </div>
</section>
