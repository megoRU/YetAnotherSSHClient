<script lang="ts">
  import { onDestroy, onMount } from "svelte";

  let tooltip = $state<{ text: string; rect: DOMRect; boundary: DOMRect | null; preferLeft: boolean; inRail: boolean } | null>(null);
  let activeTarget: HTMLElement | null = null;
  let observer: MutationObserver | undefined;
  let viewportWidth = $state(0);
  let width = $state(0);
  let height = $state(0);
  const placement = $derived.by(() => {
    if (!tooltip) return null;
    const { rect, preferLeft, inRail } = tooltip;
    const minLeft = Math.max(0, tooltip.boundary?.left ?? 0) + 8;
    const maxRight = Math.min(viewportWidth, tooltip.boundary?.right ?? viewportWidth) - 8;
    const halfWidth = width / 2;
    const anchor = rect.left + rect.width / 2;
    const center = Math.min(maxRight - halfWidth, Math.max(minLeft + halfWidth, anchor));
    const side = preferLeft && rect.left - minLeft >= width + 8 ? "left" : inRail ? "right" : null;
    const below = !side && rect.top < 48;
    let left = center;
    if (side === "left") left = rect.left - 8;
    if (side === "right") left = Math.min(rect.right + 8, maxRight - width);
    return {
      left,
      anchorOffset: anchor - center,
      top: side ? rect.top + rect.height / 2 : below ? rect.bottom + 8 : rect.top - 8,
      below,
      side,
    };
  });
  const rightEdge = $derived(width - 0.5);
  const bottomEdge = $derived(height - 0.5);
  const middle = $derived(height / 2);
  const arrowSize = $derived(Math.min(5.5, Math.max(0, width / 2 - 8)));
  const arrowInset = $derived(8 + arrowSize);
  const arrowX = $derived(Math.min(width - arrowInset, Math.max(arrowInset, width / 2 + (placement?.anchorOffset ?? 0))));
  const outline = $derived([
    "M8 .5",
    placement?.below ? `H${arrowX - arrowSize}L${arrowX} ${0.5 - arrowSize}L${arrowX + arrowSize} .5` : "",
    `H${width - 8}Q${rightEdge} .5 ${rightEdge} 8`,
    placement?.side ? `V${middle - 4}L${rightEdge + 4} ${middle}L${rightEdge} ${middle + 4}` : "",
    `V${height - 8}Q${rightEdge} ${bottomEdge} ${width - 8} ${bottomEdge}`,
    !placement?.side && !placement?.below ? `H${arrowX + arrowSize}L${arrowX} ${bottomEdge + arrowSize}L${arrowX - arrowSize} ${bottomEdge}` : "",
    `H8Q.5 ${bottomEdge} .5 ${height - 8}V8Q.5 .5 8 .5Z`,
  ].join(" "));

  function targetWithAlt(target: EventTarget | null): HTMLElement | null {
    if (!(target instanceof Element)) return null;
    if (target.closest("[data-no-tooltip]")) return null;
    const labelled = target.closest<HTMLElement>("[data-alt]");
    if (labelled) return labelled.dataset.alt?.trim() ? labelled : null;
    return null;
  }

  function update(target: HTMLElement) {
    const text = target.dataset.alt?.trim() || "";
    if (!text || !target.isConnected) {
      clear();
      return;
    }

    tooltip = {
      text,
      rect: target.getBoundingClientRect(),
      boundary: target.closest("[data-alt-boundary]")?.getBoundingClientRect() ?? null,
      preferLeft: target.dataset.altSide === "left",
      inRail: Boolean(target.closest(".rail")),
    };
  }

  function show(event: PointerEvent) {
    const target = targetWithAlt(event.target);
    if (!target || target === activeTarget) return;
    observer?.disconnect();
    activeTarget = target;
    update(target);
    if (activeTarget) {
      observer?.observe(target, { attributeFilter: ["data-alt", "data-alt-side"] });
      observer?.observe(document.body, { childList: true, subtree: true });
    }
  }

  function clear() {
    observer?.disconnect();
    activeTarget = null;
    tooltip = null;
  }

  function hide(event: PointerEvent) {
    if (!activeTarget) return;
    const leaving = targetWithAlt(event.target);
    if (leaving !== activeTarget) return;
    if (targetWithAlt(event.relatedTarget) === activeTarget) return;
    clear();
  }

  onMount(() => {
    observer = new MutationObserver((records) => {
      const target = activeTarget;
      if (!target) return;
      if (!target.isConnected) {
        clear();
        return;
      }
      // Изменение подписи или списка вокруг кнопки может сдвинуть подсказку.
      if (records.some((record) => record.target !== document.body && record.target.contains(target))) update(target);
    });
  });

  onDestroy(() => observer?.disconnect());
</script>

<svelte:window bind:innerWidth={viewportWidth} onpointerover={show} onpointerout={hide} onpointerleave={clear} onblur={clear} />

{#if tooltip && placement}
  <div
    class="alt-tooltip"
    class:below={placement.below}
    class:left={placement.side === "left"}
    class:right={placement.side === "right"}
    role="tooltip"
    bind:offsetWidth={width}
    bind:offsetHeight={height}
    style:left="{placement.left}px"
    style:top="{placement.top}px"
    style:max-width={tooltip.boundary ? `min(280px, ${Math.max(0, Math.min(viewportWidth, tooltip.boundary.right) - Math.max(0, tooltip.boundary.left) - 16)}px)` : undefined}
  >
    {#if width && height}
      <svg class="outline" viewBox="0 0 {width} {height}" preserveAspectRatio="none" aria-hidden="true">
        <path d={outline} />
      </svg>
    {/if}
    <span class="text">{tooltip.text}</span>
  </div>
{/if}

<style>
  .alt-tooltip {
    display: flex;
    align-items: center;
    gap: 4px;
    position: fixed;
    z-index: 1000;
    width: max-content;
    max-width: min(280px, calc(100vw - 24px));
    padding: 6px 10px;
    border: 1px solid transparent;
    border-radius: 8px;
    box-shadow: 0 4px 16px rgba(0, 0, 0, 0.2);
    color: var(--text-primary);
    font-size: 12px;
    font-weight: 600;
    line-height: 1.25;
    text-overflow: ellipsis;
    white-space: nowrap;
    pointer-events: none;
    isolation: isolate;
    transform: translate(-50%, -100%);
    animation: tooltip-in 0.08s ease-out;
  }

  .alt-tooltip.below {
    transform: translate(-50%, 0);
  }

  .alt-tooltip.right {
    transform: translate(0, -50%);
  }

  .alt-tooltip.left {
    transform: translate(-100%, -50%);
  }

  .outline {
    position: absolute;
    inset: -1px;
    z-index: -1;
    width: calc(100% + 2px);
    height: calc(100% + 2px);
    overflow: visible;
    fill: var(--background);
    stroke: var(--border);
    stroke-linejoin: round;
  }

  .alt-tooltip.right .outline {
    transform: scaleX(-1);
  }

  .text {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  @keyframes tooltip-in {
    from {
      opacity: 0;
    }
  }
</style>
