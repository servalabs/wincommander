import { useMemo } from "react";
import { useAppState } from "../context/AppContext";
import { getCapabilitiesForSettings, getDensityForSettings, getDependencyIds } from "../lib/personaMigration";
import { isVisible, type Visibility, type VisibilityCtx } from "../lib/visibility";
import { getPersona } from "../types/settings";
import type { CapabilityBundle } from "../types/persona";
export interface UseVisibilityResult extends VisibilityCtx {
  isVisible: (visibility?: Visibility) => boolean;
}

export default function useVisibility(): UseVisibilityResult {
  const { appSettings, dependencyStatus } = useAppState();

  const density = getDensityForSettings(appSettings);
  const persona = getPersona(appSettings);
  // Keyed on the capability list itself: any settings write gives appSettings
  // a new identity, and a new Set here would invalidate every memo that
  // depends on the returned visibility context.
  const capabilityKey = getCapabilitiesForSettings(appSettings).join("|");
  const profiles = useMemo(
    () => new Set(capabilityKey ? capabilityKey.split("|") as CapabilityBundle[] : []),
    [capabilityKey],
  );
  const dependencies = useMemo(
    () => getDependencyIds(dependencyStatus),
    [dependencyStatus],
  );

  const ctx = useMemo<VisibilityCtx>(
    () => ({
      density,
      persona,
      profiles,
      dependencies,
    }),
    [density, persona, dependencies, profiles],
  );

  const canSee = useMemo(() => {
    return (visibility?: Visibility) => isVisible(visibility, ctx);
  }, [ctx]);

  return useMemo(() => ({ ...ctx, isVisible: canSee }), [ctx, canSee]);
}
