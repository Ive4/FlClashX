import { ArrowDown, ArrowUp } from 'lucide-react';

import type { ByteCount, TrafficSummary } from '../api/generated';
import { Card } from '../components/ui/card';

function rateLabel(rate: ByteCount) {
  const byteCount = BigInt(rate);
  const units = ['EB', 'PB', 'TB', 'GB', 'MB', 'KB', 'B'];
  for (const [index, unit] of units.entries()) {
    const scale = 1000n ** BigInt(units.length - 1 - index);
    if (byteCount < scale && scale !== 1n) continue;
    const tenths = (byteCount * 10n + scale / 2n) / scale;
    const fraction = tenths % 10n;
    return `${tenths / 10n}${fraction ? `.${fraction}` : ''} ${unit}/s`;
  }
}

function TrafficPlot({ samples }: { samples: TrafficSummary[] }) {
  const download = samples.map((sample) => Number(sample.downloadRate));
  const upload = samples.map((sample) => Number(sample.uploadRate));
  const scale = Math.max(1, ...download, ...upload);

  function points(values: number[]) {
    return values.map((value, index) => `${index * 400 / (values.length - 1)},${52 - 46 * value / scale}`).join(' ');
  }

  return (
    <svg role="img" aria-label="近期下载与上传速率" className="h-14 w-full" viewBox="-2 0 404 56" preserveAspectRatio="none">
      <polyline className="stroke-accent" points={points(download)} fill="none" strokeWidth="2" vectorEffect="non-scaling-stroke" />
      <polyline className="stroke-plot-up" points={points(upload)} fill="none" strokeWidth="2" vectorEffect="non-scaling-stroke" />
    </svg>
  );
}

export function TrafficCard({ traffic, samples }: { traffic: TrafficSummary | null; samples: TrafficSummary[] }) {
  return (
    <section aria-labelledby="traffic-heading">
      <h2 id="traffic-heading" className="mb-2 text-xl font-semibold text-muted">实时流量</h2>
      <Card>
        {traffic ? (
          <>
            <dl className="grid grid-cols-[repeat(auto-fit,minmax(min(100%,8.5rem),1fr))] gap-px overflow-hidden rounded-xl bg-divider">
              <div className="flex min-w-0 items-start gap-2 bg-card px-3 pt-3 pb-2">
                <ArrowDown className="mt-0.5 size-6 shrink-0 text-accent" aria-hidden="true" />
                <div className="min-w-0">
                  <dt className="text-muted">下载</dt>
                  <dd className="text-lg font-semibold tabular-nums wrap-anywhere min-[390px]:text-xl">{rateLabel(traffic.downloadRate)}</dd>
                </div>
              </div>
              <div className="flex min-w-0 items-start gap-2 bg-card px-3 pt-3 pb-2">
                <ArrowUp className="mt-0.5 size-6 shrink-0 text-accent" aria-hidden="true" />
                <div className="min-w-0">
                  <dt className="text-muted">上传</dt>
                  <dd className="text-lg font-semibold tabular-nums wrap-anywhere min-[390px]:text-xl">{rateLabel(traffic.uploadRate)}</dd>
                </div>
              </div>
            </dl>
            <div className="px-3 pb-2">
              {samples.length > 1
                ? <TrafficPlot samples={samples} />
                : <p className="px-1 py-2 text-muted">正在获取流量采样</p>}
            </div>
          </>
        ) : <p className="px-4 py-3 text-muted">连接后显示流量</p>}
      </Card>
    </section>
  );
}
