import "./IdlePauseNotice.css";

/** Quiet pill shown while background refresh is idle-paused; the panel stays visible. */
export default function IdlePauseNotice() {
  return (
    <div className="idle-pause-notice" role="status">
      Background refresh paused while idle. Move the mouse to resume.
    </div>
  );
}
