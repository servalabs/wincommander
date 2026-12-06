import { useMemo } from "react";
import HardwareSpecsCard from "../../components/dashboard/HardwareSpecsCard";
import StorageOverviewCard from "../../components/dashboard/StorageOverviewCard";
import { useLiveMetrics } from "../../context/LiveMetricsContext";
import type { SystemInfo } from "../../hooks/useBackend";

interface LiveSystemCardsProps {
  isLoading: boolean;
  systemInfo: SystemInfo | null;
  showStorage: boolean;
  systemExpanded: boolean;
  onToggleSystem: () => void;
  systemAlertOpen: boolean;
  onSystemAlertOpenChange: (open: boolean) => void;
  storageExpanded: boolean;
  onToggleStorage: () => void;
}

/**
 * The only dashboard subscriber to the two-second metrics sample. Reading it
 * at the panel root re-rendered the radar, findings and every other card on
 * each tick.
 */
export default function LiveSystemCards({
  isLoading,
  systemInfo,
  showStorage,
  systemExpanded,
  onToggleSystem,
  systemAlertOpen,
  onSystemAlertOpenChange,
  storageExpanded,
  onToggleStorage,
}: LiveSystemCardsProps) {
  const { metrics: liveMetrics, status: liveMetricsStatus } = useLiveMetrics();
  const liveSystemInfo = useMemo(() => {
    if (!liveMetrics) return systemInfo;
    const staticInfo = systemInfo ?? {
      osName: '', osVersion: '', buildNumber: '', hostname: '',
      isAdmin: false, cpu: '', cpuUsage: 0, cpuTemp: 0, ram: `${liveMetrics.ramTotalGb} GB`,
      ramUsage: 0, gpu: '', disks: [], uptime: { days: 0, hours: 0, minutes: 0 },
    };
    const healthByDisk = new Map(staticInfo.disks.map((disk) => [disk.id, disk.healthPercent]));
    return {
      ...staticInfo,
      ...liveMetrics,
      cpuTemp: liveMetrics.cpuTemp ?? 0,
      disks: liveMetrics.disks.map((disk) => ({
        ...disk,
        healthPercent: healthByDisk.get(disk.id) ?? null,
      })),
    };
  }, [systemInfo, liveMetrics]);

  return (
    <>
      <div data-tour="dashboard-hardware-specs">
        <HardwareSpecsCard
          isLoading={isLoading}
          systemInfo={liveSystemInfo}
          metricsStatus={liveMetricsStatus}
          expanded={systemExpanded}
          onToggle={onToggleSystem}
          alertOpen={systemAlertOpen}
          onAlertOpenChange={onSystemAlertOpenChange}
        />
      </div>
      {showStorage && (
        <StorageOverviewCard
          isLoading={isLoading}
          readingsStatus={liveMetricsStatus === 'stale' ? 'stale' : liveMetrics?.disksStatus ?? 'loading'}
          systemInfo={liveSystemInfo}
          expanded={storageExpanded}
          onToggle={onToggleStorage}
        />
      )}
    </>
  );
}
