import { createMemo, For, Show } from "solid-js";
import type { ReleaseGateId, ReleaseQualification } from "@cortex/workspace-domain";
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

export function ReleaseChecks(props: { qualification: ReleaseQualification }) {
  const ws = useWs();
  const fact = () => props.qualification;
  const rows = createMemo(() => Object.entries(gates).map(([id, label]) => {
    const matches = Array.isArray(fact().gates) ? fact().gates.filter(g => g?.id === id) : [];
    const status = matches.length === 1 ? matches[0].status : undefined;
    return { label, status: status && Object.hasOwn(statusLabels, status) ? status : undefined };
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
      </li>}</For></ul>
    </div>
  </section>;
}
