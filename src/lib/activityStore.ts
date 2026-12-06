// Tracks in-flight backend work. Nothing subscribes to it any more: the idle
// pause is driven by user input only, so background calls never restart it.

let pending = 0;

// Wrap any backend promise so the in-flight count tracks it. Counter is
// decremented in finally so a rejection still unwinds correctly.
export async function trackBackendWork<T>(work: Promise<T>): Promise<T> {
  pending += 1;
  try {
    return await work;
  } finally {
    pending -= 1;
  }
}

export function hasActiveBackendWork(): boolean {
  return pending > 0;
}
