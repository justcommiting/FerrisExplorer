import { create } from 'zustand'

import { createAppSlice } from './explorer/app'
import { createTabsSlice } from './explorer/tabs'
import { createNavSlice } from './explorer/nav'
import { createWindowsSlice } from './explorer/windows'
import { createTransferSlice } from './explorer/transfer'
import { createListingSlice } from './explorer/listing'
import { createSearchSlice } from './explorer/search'
import { createOpsSlice } from './explorer/ops'
import { createUndoSlice } from './explorer/undo'
import { createGitSlice } from './explorer/git'
import { createPluginsSlice } from './explorer/plugins'
import { createShellSlice } from './explorer/shell'
import { createDuplicatesSlice } from './explorer/duplicates'
import { createCompareSlice } from './explorer/compare'
import { createSpaceSlice } from './explorer/space'
import { createWorkspaceSlice } from './explorer/workspace'
import { createSettingsSlice } from './explorer/settings'
import type { Actions, State } from './explorer/state'

export type { SortColumn, SortDir, ViewMode, SmartFolder, Tab, WorkspaceDialog, Prompt, DirSize, Pane, FocusTarget, PluginRequest, ShellTarget, ShellInvocation, ShellRunView } from './explorer/model'
export { captureWorkspace } from './explorer/workspace'
export { displayItems, effectiveView } from './explorer/selectors'

export const useExplorer = create<State & Actions>()((set, get, store) => ({
  ...createAppSlice(set, get, store),
  ...createTabsSlice(set, get, store),
  ...createNavSlice(set, get, store),
  ...createWindowsSlice(set, get, store),
  ...createTransferSlice(set, get, store),
  ...createListingSlice(set, get, store),
  ...createSearchSlice(set, get, store),
  ...createOpsSlice(set, get, store),
  ...createUndoSlice(set, get, store),
  ...createGitSlice(set, get, store),
  ...createPluginsSlice(set, get, store),
  ...createShellSlice(set, get, store),
  ...createDuplicatesSlice(set, get, store),
  ...createCompareSlice(set, get, store),
  ...createSpaceSlice(set, get, store),
  ...createWorkspaceSlice(set, get, store),
  ...createSettingsSlice(set, get, store),
}))
