# Window drift fix

## Problem

The nudge animation made floating windows move down and drift each time on alt-tab.
The same offset also appeared when a window was restored from tiled state.

## Cause

I cross-checked the code in `../cyri`.

- `Request::Windows` returns a window position in `layout.tile_pos_in_workspace_view`.
  This value is in workspace-view coordinates.
  It includes `working_area.loc` (for example, the top bar height from struts).
  See `src/layout/floating.rs` (`tiles_with_ipc_layouts`, `logical_to_size_frac`) and
  `src/layout/workspace.rs` (`tiles_with_ipc_layouts`).
- `Action::MoveFloatingWindow` with `PositionChange::SetFixed` uses working-area-relative
  coordinates.
  cyri adds `working_area.loc` again in `Floating::move_window` and
  `Workspace::move_floating_window`.

So when `altdock` read `y` from IPC and sent it back with `SetFixed(y)`, cyri added
`working_area.loc.y` once more.
Every nudge moved the window down by that extra offset.
The offset stayed in the window position, so it accumulated on each alt-tab.

The snapshot restore (`restore_snapped`) had the same problem.
It saved `tile_pos_in_workspace_view` in `SnapRecord` and sent it with `SetFixed`.
This moved windows down when they came back from tiled state.

## Fix

I changed `src/altdock.rs` to use relative moves instead of `SetFixed`:

- `nudge_window` now stores the current offset from the resting position per window
  and cancels the old timer when a new nudge starts.
- Each animation tick sends `PositionChange::AdjustFixed(delta)` for `y` and
  `AdjustFixed(0.0)` for `x`.
  Deltas are the same in workspace-view and working-area coordinates, so the coordinate
  offset cancels out.
  The sum of deltas is zero at the end of the animation, so the window returns to its
  exact original position.
  `x` is never changed, so it cannot drift either.
- If a new nudge interrupts a running one, it starts from the current offset instead of
  jumping.
- `restore_snapped` now reads the current window position and sends the delta from the
  current position to the saved position with `AdjustFixed`.
  This prevents the downward shift after restoring from tiled state.

## Verification

`cargo check` passes.
I did not run the compositor and dock, so I did not see the animation on screen.
