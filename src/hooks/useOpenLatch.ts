import { useState } from "react";

/**
 * True from the first time `isOpen` is true. A dialog mounted behind this latch
 * stays mounted after it closes, so its own close and reset effects still run.
 */
export default function useOpenLatch(isOpen: boolean): boolean {
  const [hasOpened, setHasOpened] = useState(isOpen);
  if (isOpen && !hasOpened) setHasOpened(true);
  return hasOpened;
}
