import type { CapabilityBundle, Density } from "../types/persona";
import type { ThreatPersona } from "../types/settings";

export interface Visibility {
  minDensity?: Density;
  minPersona?: ThreatPersona;
  capability?: CapabilityBundle[];
  presentation?: "preset" | "detail" | "both";
  dependency?: string;
  tier?: "free" | "paid";
}

export interface VisibilityCtx {
  density: Density;
  persona: ThreatPersona;
  profiles: Set<CapabilityBundle>;
  dependencies: Set<string>;
}

const DENSITY_ORDER: Density[] = ["guided", "expert"];
const PERSONA_ORDER: ThreatPersona[] = ["casual", "secure"];

function meetsMinDensity(density: Density, minDensity: Density | undefined): boolean {
  return !minDensity || DENSITY_ORDER.indexOf(density) >= DENSITY_ORDER.indexOf(minDensity);
}

function meetsMinPersona(persona: ThreatPersona, minPersona: ThreatPersona | undefined): boolean {
  return !minPersona || PERSONA_ORDER.indexOf(persona) >= PERSONA_ORDER.indexOf(minPersona);
}

export function isVisible(visibility: Visibility | undefined, ctx: VisibilityCtx): boolean {
  if (!visibility) {
    return true;
  }

  if (!meetsMinDensity(ctx.density, visibility.minDensity)) {
    return false;
  }

  if (!meetsMinPersona(ctx.persona, visibility.minPersona)) {
    return false;
  }

  if (
    visibility.capability &&
    visibility.capability.length > 0 &&
    !visibility.capability.some(
      (capability) => capability === "essentials" || ctx.profiles.has(capability),
    )
  ) {
    return false;
  }

  if (visibility.dependency && !ctx.dependencies.has(visibility.dependency.toLowerCase())) {
    return false;
  }

  return true;
}
