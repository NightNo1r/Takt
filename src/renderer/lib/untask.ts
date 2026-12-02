import type { UntaskApi } from '../../types/preload';

export const getUntask = (): UntaskApi => {
  if (!window.untask) {
    throw new Error('Takt API not available');
  }

  return window.untask;
};
