"""Exercise the detector's actual embedded, dependency-free gaze timer."""
import ast
from pathlib import Path
from types import SimpleNamespace
import tempfile
import unittest
from unittest.mock import patch
import sys

SOURCE = Path(__file__).resolve().parents[1] / "src-tauri/commander-free/scripts/modules/privacy/privacy_shield.ps1"
script = SOURCE.read_text(encoding="utf-8").split("$embeddedScript = @'", 1)[1].split("\n'@", 1)[0]
tree = ast.parse(script)
timer = next(node for node in tree.body if isinstance(node, ast.ClassDef) and node.name == "ContinuousLookAway")
namespace = {}
exec(compile(ast.Module(body=[timer], type_ignores=[]), str(SOURCE), "exec"), namespace)
ContinuousLookAway = namespace["ContinuousLookAway"]
worker = next(node for node in tree.body if isinstance(node, ast.ClassDef) and node.name == "ShieldWorker")
run = next(node for node in worker.body if isinstance(node, ast.FunctionDef) and node.name == "run")
detect = next(node for node in ast.walk(run) if isinstance(node, ast.Try) and "raw_look_away" in ast.unparse(node))
detect_code = compile(ast.Module(body=[detect], type_ignores=[]), str(SOURCE), "exec")


class LookAwayTimerTests(unittest.TestCase):
    def test_fleet_capture_records_webcam_without_screen_grab(self):
        method = next(node for node in worker.body if isinstance(node, ast.FunctionDef) and node.name == "_capture_incident")
        captured, records, screen_grabs = [], [], []
        local = {
            "os": SimpleNamespace(makedirs=lambda *_args, **_kwargs: None, environ={}, path=SimpleNamespace(join=lambda *parts: "/".join(parts))),
            "time": SimpleNamespace(strftime=lambda *_args: "stamp", time=lambda: 100.0),
            "sys": SimpleNamespace(platform="win32"), "CAPTURES_DIR": "captures",
            "write_capture_result": lambda _path, value: records.append(value),
            "uuid": SimpleNamespace(uuid4=lambda: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"),
            "log": lambda value: captured.append(value),
        }
        exec(compile(ast.Module(body=[method], type_ignores=[]), str(SOURCE), "exec"), local)
        detector = SimpleNamespace(fleet_video_only=True, _capture_ids={}, status_msg=SimpleNamespace(emit=lambda _: None), _start_webcam_recording=lambda *args: captured.append(args) or True)
        fake_pil = SimpleNamespace(ImageGrab=SimpleNamespace(grab=lambda **_: screen_grabs.append(True)))
        with patch.dict(sys.modules, {"PIL": fake_pil}):
            local["_capture_incident"](detector, object(), "PHONE DETECTED", "device")
        self.assertEqual(screen_grabs, [])
        self.assertFalse(records[0]["screenSaved"])
        self.assertTrue(records[0]["webcamStarted"])
        self.assertEqual(captured[0], ("clip_aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa", "device"))
        self.assertEqual(detector._capture_ids["device"], "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa")

    def test_event_attaches_only_matching_capture_ids(self):
        app_class = next(node for node in tree.body if isinstance(node, ast.ClassDef) and node.name == "ShieldApp")
        method = next(node for node in app_class.body if isinstance(node, ast.FunctionDef) and node.name == "_emit_look_event")
        events = []
        local = {"emit_event": lambda *args: events.append(args)}
        exec(compile(ast.Module(body=[method], type_ignores=[]), str(SOURCE), "exec"), local)
        app = SimpleNamespace(args=SimpleNamespace(fleet_video_only=True))
        ids = {"device": "phone-id", "multi_face": "face-id"}
        local["_emit_look_event"](app, False, "PHONE DETECTED", ids)
        self.assertEqual(events[-1][2], {"phone_detected": "phone-id"})
        local["_emit_look_event"](app, True, "", ids)
        self.assertEqual(events[-1][2], {})

    def test_fleet_recording_has_a_thirty_second_limit(self):
        method = next(node for node in worker.body if isinstance(node, ast.FunctionDef) and node.name == "_start_webcam_recording")
        output = SimpleNamespace(isOpened=lambda: True, write=lambda _frame: None)
        local = {
            "os": SimpleNamespace(path=SimpleNamespace(join=lambda *parts: "/".join(parts))),
            "CAPTURES_DIR": "captures", "time": SimpleNamespace(monotonic=lambda: 100.0),
            "cv2": SimpleNamespace(VideoWriter_fourcc=lambda *_args: 0, VideoWriter=lambda *_args: output),
            "log": lambda _value: None,
        }
        exec(compile(ast.Module(body=[method], type_ignores=[]), str(SOURCE), "exec"), local)
        frame = SimpleNamespace(shape=(480, 640, 3))
        detector = SimpleNamespace(_frame_buffer=[frame], _frame_times=[100.0], _active_recordings=[], capture_speed=1, fleet_video_only=True)
        self.assertTrue(local["_start_webcam_recording"](detector, "clip_id", "device"))
        self.assertEqual(detector._active_recordings[0]["max_until"], 130.0)
        self.assertEqual(detector._active_recordings[0]["path"], "captures/clip_id_pending.avi")
        self.assertEqual(detector._active_recordings[0]["final_path"], "captures/clip_id_webcam.avi")

    def test_fleet_video_is_published_only_after_writer_is_closed(self):
        import json, os
        method = next(node for node in worker.body if isinstance(node, ast.FunctionDef) and node.name == "_finish_recording")
        results = []
        local = {"os": os, "json": json, "write_capture_result": lambda _path, value: results.append(value.copy())}
        exec(compile(ast.Module(body=[method], type_ignores=[]), str(SOURCE), "exec"), local)
        with tempfile.TemporaryDirectory() as directory:
            pending, complete, meta = (Path(directory) / name for name in ("pending.avi", "ready.avi", "meta.json"))
            pending.write_bytes(b"video")
            meta.write_text('{"screenSaved":false}', encoding="utf-8")
            released = []
            recording = {"out": SimpleNamespace(release=lambda: released.append(complete.exists())),
                         "path": str(pending), "final_path": str(complete), "metadata_path": str(meta)}
            detector = SimpleNamespace(fleet_video_only=True, status_msg=SimpleNamespace(emit=lambda _: None))
            local["_finish_recording"](detector, recording)
            self.assertEqual(released, [False])
            self.assertFalse(pending.exists())
            self.assertEqual(complete.read_bytes(), b"video")
            self.assertTrue(results[-1]["webcamSaved"])
            pending.write_bytes(b"")
            complete.unlink()
            local["_finish_recording"](detector, recording)
            self.assertTrue(pending.exists())
            self.assertFalse(complete.exists())
            self.assertFalse(results[-1]["webcamSaved"])
            pending.write_bytes(b"partial")
            recording["out"] = SimpleNamespace(release=lambda: (_ for _ in ()).throw(OSError("release failed")))
            local["_finish_recording"](detector, recording)
            self.assertTrue(pending.exists())
            self.assertFalse(complete.exists())
            self.assertFalse(results[-1]["webcamSaved"])

    def test_failed_writer_is_closed_without_publishing_a_clip(self):
        method = next(node for node in worker.body if isinstance(node, ast.FunctionDef) and node.name == "_start_webcam_recording")
        released = []
        output = SimpleNamespace(isOpened=lambda: False, release=lambda: released.append(True))
        local = {
            "os": SimpleNamespace(path=SimpleNamespace(join=lambda *parts: "/".join(parts))),
            "CAPTURES_DIR": "captures", "time": SimpleNamespace(monotonic=lambda: 100.0),
            "cv2": SimpleNamespace(VideoWriter_fourcc=lambda *_args: 0, VideoWriter=lambda *_args: output),
            "log": lambda _value: None,
        }
        exec(compile(ast.Module(body=[method], type_ignores=[]), str(SOURCE), "exec"), local)
        detector = SimpleNamespace(_frame_buffer=[SimpleNamespace(shape=(480, 640, 3))], _frame_times=[100.0],
                                   _active_recordings=[], capture_speed=1, fleet_video_only=True)
        self.assertFalse(local["_start_webcam_recording"](detector, "clip_id", "device"))
        self.assertEqual(released, [True])
        self.assertEqual(detector._active_recordings, [])

    def test_oversized_completed_recording_is_not_published(self):
        import json, os
        method = next(node for node in worker.body if isinstance(node, ast.FunctionDef) and node.name == "_finish_recording")
        local = {"os": os, "json": json, "write_capture_result": lambda *_: None}
        exec(compile(ast.Module(body=[method], type_ignores=[]), str(SOURCE), "exec"), local)
        with tempfile.TemporaryDirectory() as directory:
            pending, complete, meta = (Path(directory) / name for name in ("pending.avi", "ready.avi", "meta.json"))
            with pending.open("wb") as file: file.truncate(50 * 1024 * 1024 + 1)
            meta.write_text('{"screenSaved":false}', encoding="utf-8")
            recording = {"out": SimpleNamespace(release=lambda: None), "path": str(pending),
                         "final_path": str(complete), "metadata_path": str(meta)}
            detector = SimpleNamespace(fleet_video_only=True, status_msg=SimpleNamespace(emit=lambda _: None))
            local["_finish_recording"](detector, recording)
            self.assertFalse(complete.exists())
            self.assertTrue(pending.exists())
    def test_default_gaze_and_explicit_all_off_are_distinct(self):
        app_class = next(node for node in tree.body if isinstance(node, ast.ClassDef) and node.name == "ShieldApp")
        init = next(node for node in app_class.body if isinstance(node, ast.FunctionDef) and node.name == "__init__")
        default = next(node for node in init.body if isinstance(node, ast.If) and "detector_options_explicit" in ast.unparse(node.test))
        code = compile(ast.Module(body=[default], type_ignores=[]), str(SOURCE), "exec")
        for explicit, expected in [(False, True), (True, False)]:
            args = SimpleNamespace(detector_options_explicit=explicit, check_gaze=False, check_faces=False, check_phone=False)
            exec(code, {"self": SimpleNamespace(args=args)})
            self.assertEqual(args.check_gaze, expected)

    def test_immediate_local_default_and_ten_second_managed_delay(self):
        self.assertTrue(ContinuousLookAway(0).observe(True, 50.0))
        detector = ContinuousLookAway(10)
        self.assertFalse(detector.observe(True, 50.0))
        for second in range(51, 60):
            self.assertFalse(detector.observe(True, float(second)))
        self.assertTrue(detector.observe(True, 60.0))

    def test_attentive_and_lost_reset_the_continuous_episode(self):
        detector = ContinuousLookAway(3)
        self.assertFalse(detector.observe(True, 1.0))
        self.assertFalse(detector.observe(True, 2.0))
        self.assertFalse(detector.observe(False, 2.5))
        self.assertFalse(detector.observe(True, 3.0))
        self.assertFalse(detector.observe(True, 4.0))
        detector.reset()  # missing frame, unknown face, or detector failure
        self.assertFalse(detector.observe(True, 5.0))
        self.assertFalse(detector.observe(True, 6.0))
        self.assertFalse(detector.observe(True, 7.0))
        self.assertTrue(detector.observe(True, 8.0))

    def test_unobserved_gap_or_backwards_clock_cannot_count_as_away(self):
        detector = ContinuousLookAway(3)
        self.assertFalse(detector.observe(True, 1.0))
        self.assertFalse(detector.observe(True, 20.0))
        self.assertFalse(detector.observe(True, 19.0))
        self.assertFalse(detector.observe(True, 20.0))
        self.assertFalse(detector.observe(True, 21.0))
        self.assertTrue(detector.observe(True, 22.0))

    def test_real_detection_block_delays_gaze_without_delaying_phone_or_presence(self):
        detector = SimpleNamespace(check_phone=True, check_faces=True, check_gaze=True, buffer_frames=1,
            _device_detected_streak=0, _multi_face_detected_streak=0, _no_face_detected_streak=0,
            _face_recovery_streak=0, _presence_loss_active=False, _presence_in_grace=False, _look_away=ContinuousLookAway(3),
            phone=False, face=True, away=True)
        detector.obj_detector = SimpleNamespace(detect=lambda _: SimpleNamespace(detections=[SimpleNamespace(categories=[SimpleNamespace(category_name="cell phone")])] if detector.phone else []))
        detector.face_detector = SimpleNamespace(detect=lambda _: SimpleNamespace(face_landmarks=[object()] if detector.face else []))
        detector.profile = False
        detector._check_gaze = lambda _: "blackout" if detector.profile else "blur" if detector.away else "clear"
        detector._gaze = SimpleNamespace(observe=lambda value: value)
        detector._observe_missing_face = lambda *_: (True, False)
        def frame(now):
            env = {"self": detector, "mp_image": object(), "is_clear": True, "reason": "", "time": SimpleNamespace(monotonic=lambda: now), "now_ts": now, "log": lambda _: None}
            exec(detect_code, env)
            return env["reason"]
        self.assertEqual(frame(1.0), "")
        detector.phone = True
        self.assertEqual(frame(2.0), "PHONE DETECTED")
        detector.phone = False
        self.assertEqual(frame(3.0), "")
        detector.profile = True
        self.assertEqual(frame(3.5), "LOOK AWAY (FULL TURN)")  # independent of look-away delay
        detector.profile = False
        self.assertEqual(frame(4.0), "")  # profile resets the mild-away timer
        self.assertEqual(frame(5.0), "")
        self.assertEqual(frame(6.0), "")
        self.assertEqual(frame(7.0), "LOOK AWAY")
        detector.face = False
        self.assertEqual(frame(8.0), "PRESENCE LOST")
        detector.face = True
        self.assertEqual(frame(9.0), "")

    def test_real_orientation_classifies_slight_and_full_profile_without_extra_inference(self):
        import math
        function = next(node for node in tree.body if isinstance(node, ast.FunctionDef) and node.name == "classify_gaze_with_reason")
        local = {"np": SimpleNamespace(isfinite=math.isfinite)}
        exec(compile(ast.Module(body=[function], type_ignores=[]), str(SOURCE), "exec"), local)
        def classify(yaw):
            points = [SimpleNamespace(x=0.5, y=0.5) for _ in range(455)]
            points[234].x, points[454].x = 0.25, 0.75
            points[1].x = 0.5 + yaw * 0.5
            return local["classify_gaze_with_reason"](points)[0]
        self.assertEqual(classify(0.04), "clear")
        self.assertEqual(classify(0.2), "blur")
        self.assertEqual(classify(-0.48), "blackout")

    def test_overlay_uses_blur_for_mild_away_and_black_with_label_for_presence(self):
        function = next(node for node in tree.body if isinstance(node, ast.FunctionDef) and node.name == "overlay_presentation")
        local = {}
        exec(compile(ast.Module(body=[function], type_ignores=[]), str(SOURCE), "exec"), local)
        overlay_class = next(node for node in tree.body if isinstance(node, ast.ClassDef) and node.name == "ShieldOverlay")
        method = next(node for node in overlay_class.body if isinstance(node, ast.FunctionDef) and node.name == "update_state")
        exec(compile(ast.Module(body=[method], type_ignores=[]), str(SOURCE), "exec"), local)
        events = []
        overlay = SimpleNamespace(blurred_screen=object(), hide=lambda: events.append("hide"),
            show=lambda: events.append("show"), update=lambda: None,
            label=SimpleNamespace(hide=lambda: events.append("hide label"), show=lambda: events.append("show label"),
                                  setText=lambda text: events.append(text)))
        local["update_state"](overlay, False, "LOOK AWAY")
        self.assertEqual(overlay.presentation, "blur")
        self.assertIn("hide label", events)
        events.clear()
        local["update_state"](overlay, False, "PRESENCE LOST")
        self.assertEqual(overlay.presentation, "blackout")
        self.assertIn("PRESENCE LOST", events)
        self.assertIn("show label", events)

    def test_wake_requires_continuous_attentive_time_and_unknown_resets_it(self):
        # Execute the real smoothing and transition blocks with fake signals.
        loop = next(node for node in run.body if isinstance(node, ast.While))
        blocks = [node for node in loop.body if isinstance(node, ast.If)]
        state_blocks = [node for node in blocks if ast.unparse(node.test) == "recovery_unknown and is_clear"]
        smoothing, transition = state_blocks
        recovery = next(node for node in loop.body if isinstance(node, ast.Assign) and any(isinstance(target, ast.Name) and target.id == "recovery_unknown" for target in node.targets))
        code = compile(ast.Module(body=[recovery, smoothing, transition], type_ignores=[]), str(SOURCE), "exec")
        events = []
        detector = SimpleNamespace(_attentive_ms=0, _distracted_ms=0, _is_locked=True,
            _lock_reason="PRESENCE LOST", wake_delay_ms=300, device_wake_multiplier=2,
            multi_face_wake_multiplier=2, buffer_frames=2, _captured_for_device=False,
            _captured_for_multi_face=False, _capture_ids={}, state_changed=SimpleNamespace(emit=lambda *x: events.append(x)))
        def frame(clear=True, unknown=False, away=False, phone=False, reason="", elapsed=100):
            env = dict(self=detector, is_clear=clear, presence_unknown=unknown, raw_look_away=away, delta_ms=elapsed,
                reason=reason, device_triggered=phone, multi_face_triggered=False,
                gaze_triggered=not clear, presence_lost_triggered=False)
            exec(code, env)
        frame(); frame(); self.assertEqual(events, [])
        frame(unknown=True); frame(); frame(); self.assertEqual(events, [])
        frame(clear=False, reason="LOOK AWAY"); frame(); frame(); self.assertEqual(events, [(False, "LOOK AWAY", {})])
        frame(); self.assertEqual(events[-1], (True, "", {}))

    def test_pending_mild_away_cannot_clear_lock_and_phone_survives_unknown_face(self):
        loop = next(node for node in run.body if isinstance(node, ast.While))
        blocks = [node for node in loop.body if isinstance(node, ast.If) and ast.unparse(node.test) == "recovery_unknown and is_clear"]
        recovery = next(node for node in loop.body if isinstance(node, ast.Assign) and any(isinstance(target, ast.Name) and target.id == "recovery_unknown" for target in node.targets))
        code = compile(ast.Module(body=[recovery, *blocks], type_ignores=[]), str(SOURCE), "exec")
        events = []
        detector = SimpleNamespace(_attentive_ms=0, _distracted_ms=0, _is_locked=True,
            _lock_reason="PRESENCE LOST", wake_delay_ms=300, device_wake_multiplier=2,
            multi_face_wake_multiplier=2, buffer_frames=2, _captured_for_device=False,
            _captured_for_multi_face=False, _capture_ids={}, state_changed=SimpleNamespace(emit=lambda *x: events.append(x)))
        def frame(clear, unknown=False, away=False, reason="", elapsed=100):
            exec(code, dict(self=detector, is_clear=clear, presence_unknown=unknown, raw_look_away=away,
                delta_ms=elapsed, reason=reason))
        frame(True); frame(True, away=True); frame(True); frame(True)
        self.assertEqual(events, [])
        frame(True); self.assertEqual(events, [(True, "", {})])
        frame(False, unknown=True, reason="PHONE DETECTED")
        self.assertEqual(events[-1], (False, "PHONE DETECTED", {}))


def _node(name, kind=ast.FunctionDef, owner=None):
    body = owner.body if owner is not None else tree.body
    return next(node for node in body if isinstance(node, kind) and node.name == name)


def _load(*nodes, extra=None):
    local = dict(extra or {})
    exec(compile(ast.Module(body=list(nodes), type_ignores=[]), str(SOURCE), "exec"), local)
    return local


def _legacy_classify(landmarks, math):
    """Verbatim copy of the pre-sensitivity classifier: the Strict reference."""
    try:
        nose, left, right = landmarks[1], landmarks[234], landmarks[454]
        width = right.x - left.x
        if width <= 0.01:
            return "blackout", "invalid"
        yaw = abs((nose.x - (left.x + right.x) / 2.0) / width)
        if not math.isfinite(yaw):
            return "blackout", "invalid"
        clipped = left.x <= 0.02 or right.x >= 0.98 or getattr(landmarks[10], "y", 0.5) <= 0.02 or getattr(landmarks[152], "y", 0.5) >= 0.98
        if clipped:
            return "blur", "frame_edge"
        if yaw >= 0.46:
            return "blackout", "full_turn"
        if yaw >= 0.12:
            return "blur", "yaw"
        return "clear", "clear"
    except (IndexError, AttributeError, TypeError, ValueError):
        return "blackout", "invalid"


def _points(yaw=0.0, left=0.25, right=0.75, top=0.3, chin=0.7):
    points = [SimpleNamespace(x=0.5, y=0.5) for _ in range(455)]
    points[234].x, points[454].x = left, right
    points[1].x = (left + right) / 2 + yaw * (right - left)
    points[10].y, points[152].y = top, chin
    return points


STRICT = dict(yaw_blur=0.12, yaw_blackout=0.46, edge_margin=0.02)
BALANCED = dict(look_away_delay=3, sens=dict(yaw_blur=0.20, yaw_blackout=0.45, blur_to_blackout_seconds=30,
                away_grace_seconds=5, edge_margin=0.01, degenerate_grace_frames=8, full_turn_grace_seconds=1, yaw_hysteresis=0.2))


class SensitivityTests(unittest.TestCase):
    """Drive the real embedded classifier, timers and detection block with synthetic landmarks.
    No camera is opened and no model is loaded."""

    def setUp(self):
        import math
        self.math = math
        self.sens_cls = _load(_node("ShieldSensitivity", ast.ClassDef))["ShieldSensitivity"]
        self.classify = _load(_node("classify_gaze_with_reason"), extra={"np": SimpleNamespace(isfinite=math.isfinite)})["classify_gaze_with_reason"]
        self.gaze_state = _load(_node("GazeState", ast.ClassDef))["GazeState"]
        self.worker_methods = _load(_node("_observe_missing_face", owner=worker), _node("_check_gaze", owner=worker),
            extra={"classify_gaze_with_reason": self.classify, "os": __import__("os"), "log": lambda _: None,
                   "time": SimpleNamespace(monotonic=lambda: self.clock[0])})
        self.clock = [0.0]

    def make_detector(self, sens=None, delay=0, buffer_frames=1):
        sens = self.sens_cls(**(sens or {}))
        detector = SimpleNamespace(check_phone=True, check_faces=True, check_gaze=True, buffer_frames=buffer_frames,
            _sens=sens, _device_detected_streak=0, _multi_face_detected_streak=0, _no_face_detected_streak=0,
            _face_recovery_streak=0, _presence_loss_active=False, _presence_loss_since=None, _presence_in_grace=False,
            _look_away=ContinuousLookAway(delay, sens.blur_to_blackout_seconds), _gaze=self.gaze_state(buffer_frames),
            _invalid_streak=0, _full_turn_since=None, _full_turn_last=0.0, _debug_gaze_reason=None, _debug_gaze_events=0, _is_locked=False, _lock_reason="",
            phone=False, faces=[_points()])
        detector.obj_detector = SimpleNamespace(detect=lambda _: SimpleNamespace(detections=[SimpleNamespace(categories=[SimpleNamespace(category_name="cell phone")])] if detector.phone else []))
        detector.face_detector = SimpleNamespace(detect=lambda _: SimpleNamespace(face_landmarks=detector.faces))
        detector._check_gaze = lambda landmarks: self.worker_methods["_check_gaze"](detector, landmarks)
        detector._observe_missing_face = lambda now=None: self.worker_methods["_observe_missing_face"](detector, now)
        return detector

    def run_frame(self, detector, now):
        self.clock[0] = now
        env = {"self": detector, "mp_image": object(), "is_clear": True, "reason": "", "time": SimpleNamespace(monotonic=lambda: now),
               "now_ts": now, "log": lambda _: None}
        exec(detect_code, env)
        return env["reason"]

    def timeline(self, detector, seconds, step=0.1, start=100.0):
        """Reasons per frame, keyed by elapsed seconds (rounded to 0.1)."""
        out = {}
        for index in range(int(round(seconds / step)) + 1):
            out[round(index * step, 1)] = self.run_frame(detector, start + index * step)
        return out

    # ---- Strict is exactly the legacy behaviour -------------------------------------------------
    def test_defaults_are_the_strict_legacy_values(self):
        sens = self.sens_cls()
        self.assertEqual((sens.yaw_blur, sens.yaw_blackout, sens.blur_to_blackout_seconds, sens.away_grace_seconds,
                          sens.edge_margin, sens.degenerate_grace_frames, sens.presence_only),
                         (0.12, 0.46, 0, 0, 0.02, 0, False))
        self.assertEqual((sens.full_turn_grace_seconds, sens.yaw_hysteresis), (0, 0.0))

    def test_strict_classifier_matches_the_legacy_function_everywhere(self):
        nan = float("nan")
        cases = []
        for yaw in (0.0, 0.05, 0.1199, 0.12, 0.13, 0.2, 0.3, 0.4599, 0.46, 0.47, 0.6, -0.12, -0.46, nan):
            for left, right in ((0.25, 0.75), (0.02, 0.5), (0.0201, 0.97), (0.3, 0.98), (0.3, 0.9799), (0.5, 0.5), (0.5, 0.505), (-0.1, 0.5)):
                for top, chin in ((0.3, 0.7), (0.02, 0.7), (0.0201, 0.98), (0.3, 0.9799)):
                    cases.append(_points(yaw, left, right, top, chin))
        cases.append([])  # IndexError path
        for points in cases:
            self.assertEqual(self.classify(points), _legacy_classify(points, self.math))
            self.assertEqual(self.classify(points, **STRICT), _legacy_classify(points, self.math))

    def test_strict_timeline_is_unchanged_blur_immediately_and_never_escalates(self):
        detector = self.make_detector()
        detector.faces = [_points(0.13)]
        reasons = self.timeline(detector, 60)
        self.assertEqual(reasons[0.0], "LOOK AWAY")
        self.assertEqual({reason for reason in reasons.values()}, {"LOOK AWAY"})

    def test_strict_presence_loss_is_a_blackout_at_the_latch_with_no_grace(self):
        detector = self.make_detector(buffer_frames=1)
        detector.faces = []
        reasons = self.timeline(detector, 1.0)
        self.assertEqual(reasons[0.4], "")
        self.assertEqual(reasons[0.5], "PRESENCE LOST")
        self.assertEqual({v for k, v in reasons.items() if k >= 0.5}, {"PRESENCE LOST"})

    # ---- Turn tolerance, delay, jitter -------------------------------------------------------------
    def test_balanced_ignores_small_turns_that_strict_blurs(self):
        detector = self.make_detector(BALANCED["sens"], BALANCED["look_away_delay"])
        detector.faces = [_points(0.17)]
        self.assertEqual({v for v in self.timeline(detector, 30).values()}, {""})
        strict = self.make_detector()
        strict.faces = [_points(0.17)]
        self.assertEqual(self.run_frame(strict, 100.0), "LOOK AWAY")

    def test_look_away_grace_then_blur_then_timeout_blackout(self):
        detector = self.make_detector(BALANCED["sens"], BALANCED["look_away_delay"])
        detector.faces = [_points(0.25)]
        reasons = self.timeline(detector, 35)
        self.assertEqual(reasons[2.9], "")
        self.assertEqual(reasons[3.0], "LOOK AWAY")
        self.assertEqual(reasons[32.9], "LOOK AWAY")
        self.assertEqual(reasons[33.0], "LOOK AWAY (TIMEOUT)")
        self.assertEqual(reasons[35.0], "LOOK AWAY (TIMEOUT)")

    def test_jitter_back_to_the_screen_restarts_the_grace(self):
        detector = self.make_detector(BALANCED["sens"], BALANCED["look_away_delay"])
        now = 100.0
        for _ in range(6):  # 1.5 s away, then a glance back, repeatedly
            for _ in range(15):
                detector.faces = [_points(0.25)]
                self.assertEqual(self.run_frame(detector, now), "")
                now += 0.1
            detector.faces = [_points(0.02)]
            self.assertEqual(self.run_frame(detector, now), "")
            now += 0.1

    def test_zero_escalation_never_blacks_out_a_blur(self):
        sens = dict(BALANCED["sens"], blur_to_blackout_seconds=0)
        detector = self.make_detector(sens, 3)
        detector.faces = [_points(0.25)]
        reasons = self.timeline(detector, 120, step=0.5)
        self.assertEqual({v for k, v in reasons.items() if k >= 3.0}, {"LOOK AWAY"})

    def test_full_turn_without_a_grace_is_still_an_instant_blackout(self):
        detector = self.make_detector(dict(BALANCED["sens"], full_turn_grace_seconds=0), BALANCED["look_away_delay"])
        detector.faces = [_points(0.6)]
        self.assertEqual(self.timeline(detector, 0.5)[0.2], "LOOK AWAY (FULL TURN)")

    def test_side_of_the_face_blacks_out_after_a_one_second_grace(self):
        detector = self.make_detector(BALANCED["sens"], BALANCED["look_away_delay"])
        detector.faces = [_points(0.6)]
        reasons = self.timeline(detector, 3)
        self.assertEqual({v for k, v in reasons.items() if k < 0.9}, {""})
        self.assertEqual({v for k, v in reasons.items() if k >= 1.2}, {"LOOK AWAY (FULL TURN)"})
        # A tilt or partly visible face (below the side-on threshold) stays a blur, never a blackout.
        tilted = self.make_detector(BALANCED["sens"], BALANCED["look_away_delay"])
        tilted.faces = [_points(0.3)]
        self.assertEqual({v for k, v in self.timeline(tilted, 20).items() if k >= 3.0}, {"LOOK AWAY"})
        detector.faces = [_points(0.02)]  # turning back before the grace ends never blacks out
        fresh = self.make_detector(BALANCED["sens"], BALANCED["look_away_delay"])
        fresh.faces = [_points(0.6)]
        seen = [self.run_frame(fresh, 100 + i * 0.1) for i in range(8)]
        fresh.faces = [_points(0.02)]
        seen += [self.run_frame(fresh, 101 + i * 0.1) for i in range(10)]
        self.assertNotIn("LOOK AWAY (FULL TURN)", seen)
        self.assertEqual(seen[-1], "")

    def test_hysteresis_keeps_a_blur_until_the_head_is_clearly_back(self):
        detector = self.make_detector(BALANCED["sens"], 0)
        gaze = lambda yaw: self.worker_methods["_check_gaze"](detector, _points(yaw))
        self.assertEqual(gaze(0.19), "clear")
        self.assertEqual(gaze(0.21), "blur")
        self.assertEqual(gaze(0.17), "clear")    # overlay not up yet: no hysteresis
        detector._is_locked, detector._lock_reason = True, "LOOK AWAY"
        self.assertEqual(gaze(0.17), "blur")     # overlay up: below 0.20 but above 0.20 * (1 - 0.2)
        self.assertEqual(gaze(0.15), "clear")
        detector._is_locked, detector._lock_reason = False, ""
        self.assertEqual(gaze(0.17), "clear")    # must cross the full threshold again
        strict = self.make_detector()
        strict._is_locked, strict._lock_reason = True, "LOOK AWAY"
        strict_gaze = lambda yaw: self.worker_methods["_check_gaze"](strict, _points(yaw))
        self.assertEqual(strict_gaze(0.13), "blur")
        self.assertEqual(strict_gaze(0.115), "clear")  # strict has no hysteresis

    def test_half_glances_around_the_threshold_never_blur_in_balanced(self):
        detector = self.make_detector(BALANCED["sens"], BALANCED["look_away_delay"])
        seen = set()
        for index in range(300):  # 30 s alternating just below / just above the 0.20 threshold
            detector.faces = [_points(0.21 if index % 2 else 0.17)]
            seen.add(self.run_frame(detector, 100 + index * 0.1))
        self.assertEqual(seen, {""})

    # ---- Multi-face and phone are instant in every mode ---------------------------------------------
    def test_multi_face_and_phone_are_instant_blackouts_in_every_mode(self):
        for sens, delay in ((None, 0), (BALANCED["sens"], 2), (dict(BALANCED["sens"], presence_only=True, away_grace_seconds=60), 30)):
            detector = self.make_detector(sens, delay)
            detector.faces = [_points(), _points()]
            self.assertEqual(self.run_frame(detector, 100.0), "MULTIPLE FACES")
            detector.faces = [_points()]
            detector.phone = True
            self.assertEqual(self.run_frame(detector, 101.0), "PHONE DETECTED")

    # ---- Presence grace -----------------------------------------------------------------------------------
    def test_presence_grace_blurs_after_the_delay_then_blacks_out(self):
        detector = self.make_detector(BALANCED["sens"], BALANCED["look_away_delay"])
        detector.faces = []
        reasons = self.timeline(detector, 17)
        self.assertEqual(reasons[0.5], "")    # latched; the look-away delay still applies
        self.assertEqual(reasons[3.4], "")
        self.assertEqual(reasons[3.5], "PRESENCE LOST (GRACE)")
        self.assertEqual(reasons[5.4], "PRESENCE LOST (GRACE)")
        self.assertEqual(reasons[5.5], "PRESENCE LOST")
        self.assertEqual(reasons[17.0], "PRESENCE LOST")

    def test_presence_grace_reasons_keep_the_presence_class_and_presentation(self):
        presentation = _load(_node("overlay_presentation"))["overlay_presentation"]
        self.assertEqual(presentation(False, "PRESENCE LOST (GRACE)"), "blur")
        self.assertEqual(presentation(False, "PRESENCE LOST"), "blackout")
        self.assertEqual(presentation(False, "LOOK AWAY"), "blur")
        self.assertEqual(presentation(False, "LOOK AWAY (TIMEOUT)"), "blackout")
        self.assertEqual(presentation(False, "LOOK AWAY (FULL TURN)"), "blackout")
        self.assertEqual(presentation(False, "MULTIPLE FACES"), "blackout")
        self.assertIn("PRESENCE LOST", "PRESENCE LOST (GRACE)")  # backend classifies by substring

    def test_returning_before_the_grace_ends_clears_the_blur_without_a_blackout(self):
        detector = self.make_detector(BALANCED["sens"], BALANCED["look_away_delay"])
        detector.faces = []
        self.timeline(detector, 6.0)
        detector.faces = [_points()]
        now = 106.1
        seen = []
        for _ in range(20):
            seen.append(self.run_frame(detector, now)); now += 0.1
        self.assertNotIn("PRESENCE LOST", seen)
        self.assertEqual(seen[-1], "")

    # ---- Frame edge, degenerate landmarks, presence only ---------------------------------------------------
    def test_edge_margin_relaxes_the_frame_edge_blur_only_when_configured(self):
        near_edge = _points(0.0, left=0.015, right=0.7)
        self.assertEqual(self.classify(near_edge, **STRICT), ("blur", "frame_edge"))
        self.assertEqual(self.classify(near_edge, yaw_blur=0.18, yaw_blackout=0.46, edge_margin=0.01)[0], "clear")
        self.assertEqual(self.classify(_points(0.0, left=0.005, right=0.7), 0.18, 0.46, 0.01), ("blur", "frame_edge"))
        self.assertEqual(self.classify(_points(0.0, left=0.0, right=0.7), 0.18, 0.46, 0.0), ("blur", "frame_edge"))

    def test_degenerate_landmarks_get_a_short_grace_then_blackout(self):
        degenerate = _points(0.0, left=0.5, right=0.5)
        strict = self.make_detector(buffer_frames=1)
        strict.faces = [degenerate]
        strict_reasons = [self.run_frame(strict, 100 + i * 0.1) for i in range(5)]
        self.assertEqual(strict_reasons[2], "LOOK AWAY (FULL TURN)")  # 3 consecutive frames, as today
        graced = self.make_detector(BALANCED["sens"], 0, buffer_frames=1)
        graced.faces = [degenerate]
        reasons = [self.run_frame(graced, 100 + i * 0.1) for i in range(14)]
        self.assertEqual(set(reasons[:8]), {"LOOK AWAY"})      # eight soft-blur frames
        self.assertNotIn("LOOK AWAY (FULL TURN)", reasons[:9])
        self.assertEqual(reasons[-1], "LOOK AWAY (FULL TURN)")
        graced.faces = [_points()]
        self.run_frame(graced, 102.0)
        self.assertEqual(graced._invalid_streak, 0)

    def test_presence_only_never_blurs_a_face_in_frame_but_still_loses_presence(self):
        detector = self.make_detector(dict(BALANCED["sens"], presence_only=True), 2)
        for face in (_points(0.3), _points(0.5), _points(0.0, left=0.0, right=0.6), _points(0.0, left=0.5, right=0.5)):
            detector.faces = [face]
            self.assertEqual({v for v in self.timeline(detector, 5, 0.25).values()}, {""})
        detector.faces = []
        reasons = self.timeline(detector, 16.0, start=300.0)
        self.assertEqual(reasons[16.0], "PRESENCE LOST")

    def test_unsafe_values_are_clamped_or_defaulted(self):
        sens = self.sens_cls(yaw_blur=float("nan"), yaw_blackout="x", blur_to_blackout_seconds=-5,
                             away_grace_seconds=10**6, edge_margin=9, degenerate_grace_frames=500)
        self.assertEqual((sens.yaw_blur, sens.yaw_blackout, sens.blur_to_blackout_seconds), (0.12, 0.46, 0))
        self.assertEqual((sens.away_grace_seconds, sens.edge_margin, sens.degenerate_grace_frames), (120, 0.05, 60))
        self.assertEqual((sens.full_turn_grace_seconds, sens.yaw_hysteresis), (0, 0.0))
        inverted = self.sens_cls(yaw_blur=0.4, yaw_blackout=0.2)
        self.assertGreaterEqual(inverted.yaw_blackout, inverted.yaw_blur + 0.05 - 1e-9)

    def test_overlay_label_hides_the_internal_reason_suffixes(self):
        overlay_class = _node("ShieldOverlay", ast.ClassDef)
        method = _node("update_state", owner=overlay_class)
        local = _load(_node("overlay_presentation"), method)
        texts = []
        overlay = SimpleNamespace(blurred_screen=None, hide=lambda: None, show=lambda: None, update=lambda: None,
            label=SimpleNamespace(hide=lambda: None, show=lambda: None, setText=texts.append))
        for reason in ("LOOK AWAY (TIMEOUT)", "PRESENCE LOST (GRACE)", "LOOK AWAY (FULL TURN)"):
            local["update_state"](overlay, False, reason)
        self.assertEqual(texts, ["LOOK AWAY", "PRESENCE LOST", "LOOK AWAY"])

    def test_timeout_clock_belongs_to_the_active_blur_and_ignores_stalls(self):
        timer = ContinuousLookAway(2, 10)
        self.assertFalse(timer.observe(True, 0.0)); self.assertFalse(timer.timed_out(0.0))
        self.assertTrue(timer.observe(True, 2.0)); self.assertFalse(timer.timed_out(11.9))
        self.assertTrue(timer.observe(True, 3.0)); self.assertTrue(timer.timed_out(12.0))
        self.assertFalse(timer.observe(True, 20.0)); self.assertFalse(timer.timed_out(20.0))  # >2 s unobserved gap restarts
        self.assertFalse(ContinuousLookAway(0, 0).timed_out(1e9))


if __name__ == "__main__":
    unittest.main()
