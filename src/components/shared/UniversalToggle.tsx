// Compatibility shim — renders ToggleTile with the same props.
// Keeps all existing callsites working without any changes.
import { memo } from "react";
import ToggleTile from "./ToggleTile";
import type { ToggleTileProps } from "./ToggleTile";

export type UniversalToggleProps = ToggleTileProps;

function UniversalToggle(props: ToggleTileProps) {
  return <ToggleTile {...props} />;
}

export default memo(UniversalToggle);
