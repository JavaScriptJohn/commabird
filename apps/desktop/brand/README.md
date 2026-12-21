# CommaBird artwork

The golden chick faces right and keeps its eye open while listening. The cream comma sits inside the folded wing. Use the shared `Bird` and `Wordmark` components for app content. A nearby text label carries the meaning for screen readers. Status text, voice levels and the checkmark carry recording state.

- `commabird.png` is the transparent, full-color original generated with OpenAI ImageGen from the selected bright-eyed chick concept. Keep the tail, feet and two sound marks inside the image bounds.
- `tray.svg` is a separate silhouette drawn on a 16-unit grid. The eye and comma are transparent so they remain distinct on both light and dark taskbars.
- `src/perch.tsx` and `src/perch.css` draw the daylight and twilight landscapes behind the original bird. The art is decorative and follows the system theme.

After installing workspace dependencies, regenerate the desktop icons from the repository root with `npm run icons --workspace @commabird/desktop`. This writes the desktop PNG, ICNS and ICO files and a 144 px tray mask into `apps/desktop/src-tauri/icons`. Check the regenerated assets into source control with the originals.

## Visual checks

Run `npm run dev --workspace @commabird/desktop`. Use the local address Vite prints. The browser uses sample data and simulated controls. The native app connects these same views to Rust.

| View | Append to the local URL |
| --- | --- |
| Home and first run | `/` and `/?onboarding&offline` |
| Sharing and the public repository | `/#share` |
| Empty and populated history | `/?empty#history` and `/#history` |
| Listening with a partial sentence | `/pill.html?mode=recording&partial=Let%E2%80%99s%20meet%20at%20four.` |
| Command and learning | `/pill.html?mode=recording&message=command` and `/pill.html?mode=learn&message=CommaBird` |
| Call cards | `/callcard.html?offer=Teams`, `/callcard.html?recording=Teams` and `/callcard.html?saved=Weekly%20sync` |
| Window picker | `/picker.html?name=Codex` and `/picker.html?name=Codex&already` |

Check the desktop at 760 × 560 and 960 × 680. Check the chip at 380 × 150 and the call card at 360 × 140. Test light and dark themes, keyboard focus and reduced motion. The three-key shortcut must stay readable, every action must fit, and the practice area should stay in place while the sample runs.
