// Typed wrappers around the Tauri commands in src-tauri/src/api.rs.
import { fsApi, fsEvents } from './api/fs'
import { searchApi, searchEvents } from './api/search'
import { shellApi, shellEvents } from './api/shell'
import { gitApi } from './api/git'
import { pluginsApi } from './api/plugins'
import { opsApi, opsEvents } from './api/ops'
import { spaceApi } from './api/space'
import { duplicatesApi, duplicatesEvents } from './api/duplicates'
import { compareApi, compareEvents } from './api/compare'
import { settingsApi } from './api/settings'
import { appApi } from './api/app'

export { type VNode, type ArchiveLocation, type Places, type DriveUsage, type Preview, type DirSizeEvent } from './api/fs'
export { type SavedSearch, type KeyPrefs, type WorkspaceTab, type Workspace, type WorkspaceList, type Settings } from './api/settings'
export { type SmartCount, type JumpHit, type IndexState, type ContentSnippet, type ContentMatches, type SearchStarted, type SearchEvent } from './api/search'
export { type ShellLine, type ShellLinesEvent, type ShellExitEvent, type ShellDoneEvent } from './api/shell'
export { type GitStatus, type GitDiscard, type BlameLine, type GitBlame } from './api/git'
export { type PluginWhen, type PluginAction, type PluginPreviewer, type PluginView, type PluginError, type PluginReport, type PluginRunRef, type PluginPlan, type PluginPreviewResult } from './api/plugins'
export { type OpProgress, type Conflict, type Resolution, type TrashOutcome, type CreatedItem, type SetAside, type WrittenUndo, type MoveOutcome, type RenameOutcome, type RestoreOutcome, type DropPlan } from './api/ops'
export { spaceHistory, type SpaceNode, type DeleteSummary, type SpacePeriod, type SpaceChange, type SpaceChanges } from './api/space'
export { type DupMember, type DupGroup, type DupScan, type DupProgress, type DupDone, type DupTrashOutcome } from './api/duplicates'
export { type CompareBy, type CompareStatus, type ComparePick, type CompareBulk, type CompareStat, type CompareEntry, type CompareSkip, type Comparison, type CompareProgress, type CompareDone, type SyncSummary, type SyncProgress, type SyncOutcome, type SyncDone } from './api/compare'
export { newRequestId, type ListingChunk } from './api/requests'
export { type UpdateInfo } from './api/app'
export { errorText } from './api/errors'

/** Every typed command wrapper, composed from the feature modules. Keys must stay unique. */
export const api = {
  ...fsApi,
  ...searchApi,
  ...shellApi,
  ...gitApi,
  ...pluginsApi,
  ...opsApi,
  ...spaceApi,
  ...duplicatesApi,
  ...compareApi,
  ...settingsApi,
  ...appApi,
}

/** Every window-level event listener, composed from the feature modules. Keys must stay unique. */
export const events = {
  ...fsEvents,
  ...searchEvents,
  ...shellEvents,
  ...opsEvents,
  ...duplicatesEvents,
  ...compareEvents,
}
