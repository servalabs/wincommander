export interface RemovalOutcome {
  /** Keep the REMOVE button visible. */
  stillInstalled: boolean;
  /** Persist "removed" into settings only when Windows confirms it. */
  confirmedRemoved: boolean;
  /** User-facing failure text; null on a confirmed removal. */
  failureMessage: string | null;
}

// The post-removal presence probe is the source of truth: a request that
// "succeeded" while the app is still present failed, and a request that timed
// out after the app was actually removed succeeded. Only when the probe itself
// fails does the backend's own (verified) result decide.
export function resolveRemovalOutcome(
  name: string,
  backendError: string | null,
  probeInstalled: boolean | null,
): RemovalOutcome {
  if (probeInstalled === false) {
    return { stillInstalled: false, confirmedRemoved: true, failureMessage: null };
  }
  if (backendError) {
    return { stillInstalled: true, confirmedRemoved: false, failureMessage: `Could not remove ${name}: ${backendError}` };
  }
  if (probeInstalled === true) {
    return {
      stillInstalled: true,
      confirmedRemoved: false,
      failureMessage: `${name} removal finished, but Windows still reports ${name} as installed.`,
    };
  }
  return { stillInstalled: false, confirmedRemoved: true, failureMessage: null };
}
