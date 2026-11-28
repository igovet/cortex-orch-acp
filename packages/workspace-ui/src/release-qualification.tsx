import { createMemo, createResource, createSignal, For, Show } from "solid-js";
import { FEATURES, type ReleaseGateId, type ReleaseQualification, type ReleaseGateDiagnostic, type ReleaseLogRef } from "@cortex/workspace-domain";
import { useWs } from "./ctx";

const gates = {
  package_stamp: "releasePackageStamp",
  generated_contracts: "releaseGenerated",
  pinned_dependencies: "releasePins",
  no_paid_suite: "releaseNoPaid",
  archive_build: "releaseArchiveBuild",
  installed_desktop: "releaseInstalled",
} as const satisfies Record<ReleaseGateId, string>;
const statusLabels = {
  failed: "releaseFailed", incomplete: "releaseIncomplete", not_run: "releaseNotRun", passed: "releasePassed",
} as const;
const reasons = {
  not_run: "releaseNoRun",
  binding_changed: "releaseBindingChanged",
  source_unobservable: "releaseSourceUnobservable",
  source_changed: "releaseSourceChanged",
  source_archive_unbound: "releaseUnbound",
  checks_required: "releaseChecksRequired",
} as const;
const digest = (value: string | null | undefined) => typeof value === "string" && /^[a-f0-9]{64}$/.test(value);

function FailureDetails(props: { diagnostic: ReleaseGateDiagnostic; projectId: string; taskId: string }) {
  const ws = useWs();
  const [open, setOpen] = createSignal(false);
  const log = () => {
    const ref = props.diagnostic.logRef;
    return ref && digest(ref.id) && digest(ref.sha256) && Number.isSafeInteger(ref.sizeBytes)
      && ref.sizeBytes > 0 && ref.sizeBytes <= 32768 && ws.can(FEATURES.releaseLog) && ws.store.readReleaseLog ? ref : undefined;
  };
  const [content] = createResource(() => open() && log(), async (ref: ReleaseLogRef) => {
    try { return { text: await ws.store.readReleaseLog!(props.projectId, props.taskId, ref) }; }
    catch { return { error: true }; }
  });
  const failures = () => Array.isArray(props.diagnostic.rustFailures) ? props.diagnostic.rustFailures.filter(f =>
    f && (f.kind === "test" || f.kind === "harness") && typeof f.name === "string" && f.name.length > 0) : [];
  return <div class="release-checks__details">
    <Show when={Number.isInteger(props.diagnostic.exitCode)}><div>{ws.t("releaseExitCode")} {props.diagnostic.exitCode}</div></Show>
    <For each={Array.isArray(props.diagnostic.testFastFailures) ? props.diagnostic.testFastFailures : []}>{line => <div class="mono">{line}</div>}</For>
    <Show when={failures().length}><dl>
      <For each={["test", "harness"] as const}>{kind => <Show when={failures().some(f => f.kind === kind)}>
        <dt>{ws.t(kind === "test" ? "releaseFailedTests" : "releaseFailedHarness")}</dt>
        <For each={failures().filter(f => f.kind === kind)}>{f => <dd class="mono">{f.name}<Show when={f.harness}> ({f.harness})</Show></dd>}</For>
      </Show>}</For>
    </dl></Show>
    <Show when={log()}>
      <button type="button" class="btn sm" aria-expanded={open()} onClick={() => setOpen(v => !v)}>{ws.t(open() ? "releaseLogClose" : "releaseLogOpen")}</button>
      <Show when={open()}><Show when={!content.loading} fallback={<p role="status">{ws.t("releaseLogLoading")}</p>}>
        <Show when={content()?.text !== undefined} fallback={<p role="alert">{ws.t("releaseLogError")}</p>}>
          <pre>{content()?.text}</pre>
        </Show>
      </Show></Show>
    </Show>
  </div>;
}

export function ReleaseChecks(props: { qualification: ReleaseQualification; projectId: string; taskId: string }) {
  const ws = useWs();
  const fact = () => props.qualification;
  const rows = createMemo(() => Object.entries(gates).map(([id, label]) => {
    const matches = Array.isArray(fact().gates) ? fact().gates.filter(g => g?.id === id) : [];
    const status = matches.length === 1 ? matches[0].status : undefined;
    return { label, diagnostic: (status === "failed" || status === "incomplete") && fact().diagnostics?.[id as ReleaseGateId], status: status && Object.hasOwn(statusLabels, status) ? status : undefined };
  }));
  const qualified = () => fact().profile === "cortex_desktop_deb_v1" && !fact().reason && fact().state === "qualified" && digest(fact().sourceDigest) && fact().sourceDigest === fact().checkoutSourceDigest && digest(fact().archiveSha256)
    && fact().gates?.length === rows().length && rows().every(row => row.status === "passed");
  const reason = () => {
    const value = fact().reason;
    return value && Object.hasOwn(reasons, value) ? reasons[value] : undefined;
  };
  const heading = () => ws.t(qualified() ? "releaseQualified" : fact().state === "blocked" ? "releaseBlocked" : "releasePending");
  return <section class="rcard release-checks" aria-label={ws.t("releaseChecks")}>
    <div class="rcard-h">{ws.t("releaseChecks")}<span class="r">{heading()}</span></div>
    <div class="rcard-b">
      <p>{ws.t(fact().channel === "release" ? "verifyReleasePackage" : "verifyDevPackage")}</p>
      <Show when={reason()}>{key => <p>{ws.t(key())}</p>}</Show>
      <dl class="release-checks__digests">
        <dt>{ws.t("releaseCheckoutDigest")}</dt>
        <dd class="mono">{digest(fact().checkoutSourceDigest) ? fact().checkoutSourceDigest : ws.t("releaseNotReported")}</dd>
        <Show when={digest(fact().sourceDigest) && fact().sourceDigest !== fact().checkoutSourceDigest}>
          <dt>{ws.t("releaseSourceDigest")}</dt><dd class="mono">{fact().sourceDigest}</dd>
        </Show>
        <dt>{ws.t("releaseArchiveDigest")}</dt>
        <dd class="mono">{digest(fact().archiveSha256) ? fact().archiveSha256 : ws.t("releaseNotReported")}</dd>
      </dl>
      <ul class="release-checks__gates"><For each={rows()}>{row => <li>
        <span>{ws.t(row.label)}</span>
        <span classList={{ "st-warn": row.status === "failed" || row.status === "incomplete", muted: row.status !== "failed" && row.status !== "incomplete" }}>
          {ws.t(row.status ? statusLabels[row.status] : "releaseNotReported")}
        </span>
        <Show when={row.diagnostic} keyed>{diagnostic => <FailureDetails diagnostic={diagnostic} projectId={props.projectId} taskId={props.taskId} />}</Show>
      </li>}</For></ul>
    </div>
  </section>;
}
