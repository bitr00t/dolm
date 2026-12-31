import sys
from pathlib import Path

# The lab scripts are plain modules next to this directory, not a package.
sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
