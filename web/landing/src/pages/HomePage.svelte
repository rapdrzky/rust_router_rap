<script lang="ts">
  type Lang = 'rust' | 'python';

  let lang = $state<Lang>('rust');
  const snippets: Record<Lang, { label: string }> = {
    rust: { label: 'Rust' },
    python: { label: 'Python' },
  };

  function pick(next: Lang) {
    lang = next;
  }
</script>

<section class="wrap hero">
  <div class="hero-copy">
    <h1 class="hero-title">
      <span>Faster Upstream</span>
      <span class="accent">Faster Response</span>
    </h1>
    <p class="hero-lede">
      One endpoint for every AI provider. OpenAI compatible routing, fallbacks,
      and usage tracking with zero client changes.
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
  <div class="codecard">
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
      <div class="code-reveal">
      <pre class="codeblock"><code><span class="tok-key">use</span> async_openai::&#123;config::OpenAIConfig, types::chat::&#123;
    ChatCompletionRequestUserMessage <span class="tok-key">as</span> UserMsg,
    CreateChatCompletionRequestArgs,
&#125;, Client&#125;;

#[tokio::main]
<span class="tok-key">async fn</span> <span class="tok-fn">main</span>() -&gt; Result&lt;(), Box&lt;dyn std::error::Error&gt;&gt; &#123;
    <span class="tok-key">let</span> client = Client::<span class="tok-fn">with_config</span>(
        OpenAIConfig::<span class="tok-fn">new</span>()
            .<span class="tok-fn">with_api_base</span>(<span class="tok-str">"https://router.rapzky.dev/v1"</span>)
            .<span class="tok-fn">with_api_key</span>(<span class="tok-str">"rr_your_api_key"</span>),
    );
    <span class="tok-key">let</span> request = CreateChatCompletionRequestArgs::<span class="tok-fn">default</span>()
        .<span class="tok-fn">model</span>(<span class="tok-str">"rapstrong-v1.0-flash"</span>)
        .<span class="tok-fn">messages</span>([UserMsg::<span class="tok-fn">from</span>(<span class="tok-str">"Hi, Rap"</span>).<span class="tok-fn">into</span>()])
        .<span class="tok-fn">build</span>()?;
    <span class="tok-key">let</span> response = client.chat().<span class="tok-fn">create</span>(request).<span class="tok-key">await</span>?;
    <span class="tok-key">let</span> reply = response.choices&#91;0&#93;.message.content.<span class="tok-fn">unwrap_or_default</span>();
    <span class="tok-fn">println</span>!(<span class="tok-str">"&#123;reply&#125;"</span>);
    <span class="tok-fn">Ok</span>(())
&#125;</code></pre>
      </div>
    {:else if lang === 'python'}
      <div class="code-reveal">
      <pre class="codeblock"><code><span class="tok-key">from</span> openai <span class="tok-key">import</span> OpenAI

client = OpenAI(
    base_url=<span class="tok-str">"https://router.rapzky.dev/v1"</span>,
    api_key=<span class="tok-str">"rr_your_api_key"</span>,
)
response = client.chat.completions.<span class="tok-fn">create</span>(
    model=<span class="tok-str">"rapstrong-v1.0-flash"</span>,
    messages=[&#123;<span class="tok-str">"role"</span>: <span class="tok-str">"user"</span>, <span class="tok-str">"content"</span>: <span class="tok-str">"Hi, Rap"</span>&#125;],
)
<span class="tok-fn">print</span>(response.choices&#91;0&#93;.message.content)</code></pre>
      </div>
    {/if}

    <div class="codefoot">
      Need a Key? <a href="https://t.me/raproutercommunity" target="_blank" rel="noopener">Get your Key Here →</a>
    </div>
  </div>
</section>

