"""Compatibility import for the guarded VoxVulgi migration rehearsal."""

from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "product/engine/resources/tooling"))
import voxvulgi_surreal_full_transfer

sys.modules[__name__] = voxvulgi_surreal_full_transfer
