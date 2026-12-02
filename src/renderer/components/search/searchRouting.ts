import { resolveTaskNavigationView } from '../layout/taskNavigation';
import type { TaskSearchResultItem } from '../../../types/ipc';
import type { AppView } from '../../stores/appStore';

export const resolveSearchResultView = (result: TaskSearchResultItem): AppView => {
  return resolveTaskNavigationView(result);
};
