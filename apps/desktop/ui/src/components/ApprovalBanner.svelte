<script lang="ts">
  import type { ApprovalDecision, ApprovalScope, RiskLevel } from "../lib/types";

  interface Props {
    requestId: string;
    tool: string;
    args: unknown;
    reason: string;
    risk: RiskLevel;
    submitting?: boolean;
    resolution?: {
      decision: ApprovalDecision;
      scope: ApprovalScope;
    };
    onRespond: (decision: ApprovalDecision, scope: ApprovalScope) => void;
  }

  let {
    requestId,
    tool,
    args,
    reason,
    risk,
    submitting = false,
    resolution,
    onRespond,
  }: Props = $props();

  let argsFormatted = $derived.by(() => {
    try {
      return JSON.stringify(args, null, 2);
    } catch {
      return String(args);
    }
  });
</script>

<div class="approval-bar" class:resolved={Boolean(resolution)} data-request-id={requestId}>
  <div class="approval-head">
    <div class="approval-title">
      <span class="risk-dot risk-{risk}"></span>
      <span class="kind-label">Approval required</span>
      <span class="tool-name mono">{tool}</span>
      <span class="risk-pill mono">{risk}</span>
    </div>
    {#if resolution}
      <span
        class="resolved-pill mono"
        class:allowed={resolution.decision === "allow"}
        class:denied={resolution.decision === "deny"}
      >
        {resolution.decision} · {resolution.scope}
      </span>
    {/if}
  </div>

  <div class="reason">{reason}</div>

  <pre class="args-preview mono">{argsFormatted}</pre>

  {#if !resolution}
    <div class="actions">
      <button
        type="button"
        class="btn btn-cta"
        disabled={submitting}
        onclick={() => onRespond("allow", "once")}
      >
        Allow once
      </button>
      <button
        type="button"
        class="btn btn-subtle"
        disabled={submitting}
        onclick={() => onRespond("allow", "session")}
      >
        Allow session
      </button>
      <button
        type="button"
        class="btn btn-subtle"
        disabled={submitting}
        onclick={() => onRespond("allow", "project")}
      >
        Allow project
      </button>
      <div class="spacer"></div>
      <button
        type="button"
        class="btn btn-deny"
        disabled={submitting}
        onclick={() => onRespond("deny", "once")}
      >
        Deny
      </button>
    </div>
  {/if}
</div>

<style>
  .approval-bar {
    border: 1px solid var(--border-strong);
    background: var(--bg-surface);
    border-radius: var(--radius-md);
    padding: 12px 14px;
    display: flex;
    flex-direction: column;
    gap: 9px;
  }

  .approval-bar.resolved {
    border-color: var(--border-subtle);
    background: var(--bg-context-bar);
    opacity: 0.78;
  }

  .approval-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
  }

  .approval-title {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .risk-dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    flex-shrink: 0;
  }

  .risk-dot.risk-low {
    background: var(--status-ok);
  }

  .risk-dot.risk-medium {
    background: var(--status-warn);
  }

  .risk-dot.risk-high {
    background: var(--status-err);
  }

  .kind-label {
    font-size: 12px;
    font-weight: 500;
    color: var(--text-secondary);
  }

  .tool-name {
    font-size: 12px;
    font-weight: 600;
    color: var(--text-primary);
  }

  .risk-pill {
    font-size: 10px;
    text-transform: uppercase;
    padding: 1px 6px;
    border-radius: 4px;
    background: var(--bg-elevated);
    border: 1px solid var(--border-subtle);
    color: var(--text-muted);
  }

  .reason {
    font-size: 12.5px;
    color: var(--text-secondary);
  }

  .args-preview {
    margin: 0;
    padding: 8px 10px;
    background: var(--bg-canvas);
    border: 1px solid var(--border-subtle);
    border-radius: 6px;
    font-size: 11.5px;
    color: var(--text-secondary);
    max-height: 150px;
    overflow: auto;
    white-space: pre-wrap;
    word-break: break-word;
    user-select: text;
  }

  .actions {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
    padding-top: 2px;
  }

  .spacer {
    flex: 1;
  }

  .btn {
    height: 28px;
    padding: 0 11px;
    border-radius: 6px;
    font-size: 12px;
    font-weight: 500;
    transition: background-color 110ms ease, border-color 110ms ease, opacity 110ms ease;
  }

  .btn:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }

  .btn-cta {
    background: var(--cta-bg);
    color: var(--cta-text);
    border: 1px solid var(--cta-bg);
  }

  .btn-cta:hover:not(:disabled) {
    background: var(--cta-hover);
  }

  .btn-subtle {
    background: var(--bg-elevated);
    color: var(--text-primary);
    border: 1px solid var(--border-subtle);
  }

  .btn-subtle:hover:not(:disabled) {
    background: var(--bg-hover);
    border-color: var(--border-strong);
  }

  .btn-deny {
    background: transparent;
    color: var(--status-err);
    border: 1px solid rgba(248, 113, 113, 0.3);
  }

  .btn-deny:hover:not(:disabled) {
    background: var(--status-err-bg);
  }

  .resolved-pill {
    font-size: 10.5px;
    padding: 2px 8px;
    border-radius: 5px;
    text-transform: uppercase;
  }

  .resolved-pill.allowed {
    background: var(--status-ok-bg);
    color: var(--status-ok);
  }

  .resolved-pill.denied {
    background: var(--status-err-bg);
    color: var(--status-err);
  }
</style>
