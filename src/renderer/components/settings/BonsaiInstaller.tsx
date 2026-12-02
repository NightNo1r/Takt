import { t } from '../../lib/i18n';
import { useEffect, useRef, useState } from 'react';
import type { BonsaiInstallation } from '../../../types/ipc';
import { getUntask } from '../../lib/untask';

const STATUS_POLL_MS = 1_000;
const actionClass = 'rounded border border-border px-2 py-1 text-[12px] disabled:opacity-50';

type Props = {
  modelId: string;
  weightSize: string;
  loading: boolean;
  onReload: () => void;
  onInstall: () => void;
};

export function BonsaiInstaller({ modelId, weightSize, loading, onReload, onInstall }: Props) {
  const [info, setInfo] = useState<BonsaiInstallation | null>(null);
  const [error, setError] = useState('');
  const [attempt, setAttempt] = useState(0);
  const [submitting, setSubmitting] = useState(false);
  const [verified, setVerified] = useState(false);
  const inFlight = useRef(false);

  useEffect(() => {
    let closed = false;
    let timer: ReturnType<typeof setTimeout>;
    // Another settings session may already have started work on the shared engine.
    async function check() {
      try {
        const status = await getUntask().chat.getBonsaiInstallation({ modelId });
        if (closed) { return; }
        setInfo(status);
        if (status.installing) { timer = setTimeout(check, STATUS_POLL_MS); }
      } catch (reason) {
        if (!closed) { setInfo(null); setError(String(reason)); }
      }
    }
    void check();
    return () => { closed = true; clearTimeout(timer); };
  }, [modelId, attempt]);

  async function install() {
    if (!info || info.installing || loading || inFlight.current) { return; }
    inFlight.current = true;
    setSubmitting(true);
    setError('');
    setVerified(false);
    onInstall();
    try {
      const status = await getUntask().chat.installBonsai({ modelId });
      setInfo(status);
      setVerified(status.installed);
    } catch (reason) {
      // The files can already be installed when a later validation or model load reports an error.
      setError(String(reason));
      setAttempt(n => n + 1);
    } finally {
      inFlight.current = false;
      setSubmitting(false);
    }
  }

  const installing = submitting || info?.installing;
  let status = info ? t('Files missing') : t('Checking installation…');
  if (installing) { status = t('Bonsai installer is running…'); }
  else if (info?.installed) { status = verified ? t('Installation verified') : t('Installed'); }

  return (
    <div className="space-y-2 border-t border-border/50 px-2 py-2 text-[12px]">
      {info && (
        <>
          <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1">
            <dt>{t('Model weights')}</dt><dd className="select-text break-all font-mono text-[11px]">{info.modelPath}</dd>
            <dt>{t('Runtime')}</dt><dd className="select-text break-all font-mono text-[11px]">{info.runtimePath}</dd>
          </dl>
          <p className="text-[11px] leading-relaxed text-muted-foreground">
            {t('The installer downloads the {size} model from Hugging Face and PrismML’s fork of llama.cpp from GitHub. Verification can download missing or damaged files again. Takt checks the SHA-256 hashes of the weights and runtime archive, then clears macOS quarantine only on verified executables and libraries.', { size: weightSize })}
          </p>
        </>
      )}
      <div className="flex flex-wrap items-center gap-2">
        {(!error || info) && <span role="status" className="mr-auto">{status}</span>}
        {info && (
          <button type="button" className={actionClass} disabled={loading || installing} onClick={() => void install()}>
            {info.installed ? t('Verify installation') : t('Install model')}
          </button>
        )}
        {info?.installed && (
          <button type="button" className={actionClass} disabled={loading || installing} onClick={onReload}>
            {loading ? t('Loading…') : t('Reload model')}
          </button>
        )}
        {!info && error && (
          <button type="button" className={actionClass} onClick={() => { setError(''); setAttempt(n => n + 1); }}>
            {t('Check again')}
          </button>
        )}
      </div>
      {error && <p role="alert" className="text-destructive">{t(error)}</p>}
    </div>
  );
}
