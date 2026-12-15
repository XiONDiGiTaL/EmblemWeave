# Phase D: Deployment Guide

## Overview

This guide covers the production deployment process for EmblemWeave after Phase D hardening. It includes pre-deployment checks, deployment steps, verification, and rollback procedures.

The PowerShell examples use `$InstallDir` for your EmblemWeave installation folder. Set `$InstallDir = "<install-folder>"` in each PowerShell session before running them.

## Prerequisites

### Build Environment
- Windows 10/11 with Visual Studio 2022 Community or later
- MSVC 14.52.37025+
- LLVM/Clang 23.1.5+
- CMake 4.4.4+
- Ninja 1.13.2+
- Rust 1.85+ (MSVC toolchain)

### Target Deployment
- Windows 10/11 (x64)
- Minimum 8 GB RAM (16 GB recommended for builds)
- 20 GB free disk space for storage systems
- GPU with Vulkan 1.3+ support (for runtime)

## Pre-Deployment Checklist

### 1. Build Verification
```bash
# Run full test suite
cd apps/emblemweave
cargo test --release

# Verify all 378+ tests pass
# Expected: 378 passed, 0 failed, 11 ignored

# Build production binaries
cargo build --release

# Verify both binaries exist and have the expected size
ls -la target/release/EmblemWeave.exe
# Expected: ~18.5 MB
ls -la target/release/ew-storage.exe
# Expected: ~1.4 MB
```

### 2. Test Results Verification
All Phase D tests must pass:
- [ ] storage_manager: 9/9 tests
- [ ] romfs_store: 7/7 tests
- [ ] object_store: 5/5 tests
- [ ] pipeline_cache: 4/4 tests
- [ ] Full regression suite: 378+ tests

### 3. Backup Current Deployment
```powershell
# Create timestamped backup directory
$timestamp = Get-Date -Format "yyyyMMdd-HHmmss"
$backupDir = "$InstallDir\backups\pre-deploy-$timestamp"
New-Item -ItemType Directory -Path $backupDir -Force

# Backup current binary
Copy-Item "$InstallDir\EmblemWeave.exe" "$backupDir\"

# Verify backup
Get-Item "$backupDir\EmblemWeave.exe"
```

### 4. Verify User Data Directories
Ensure these directories exist and are writable:
- `<install-folder>\data\` - User config, saves, logs
- `<install-folder>\backups\` - Binary backups
- `<install-folder>\engine\` - Runtime engine
- `<install-folder>\upscalers\` - Upscaler DLLs

## Deployment Steps

### Step 1: Deploy Binary
```powershell
# Copy new release binaries (run from the repository root)
Copy-Item ".\target\release\EmblemWeave.exe" "$InstallDir\EmblemWeave.exe" -Force
Copy-Item ".\target\release\ew-storage.exe" "$InstallDir\ew-storage.exe" -Force

# Verify deployment
Get-Item "$InstallDir\EmblemWeave.exe", "$InstallDir\ew-storage.exe"
# Expected: 18,509,312 bytes (18.5 MB) and 1,377,280 bytes (1.4 MB), current timestamps
```

### Step 2: Verify Storage Systems Initialize
Run the launcher once to initialize storage systems:
```powershell
# Start EmblemWeave (will initialize storage on first run)
Start-Process "$InstallDir\EmblemWeave.exe"

# Wait 10 seconds for initialization
Start-Sleep -Seconds 10

# Check storage directories created
Get-ChildItem "$InstallDir\data\build" -Directory
# Expected: versions, pipeline_cache, object_store, lift_store, hardlink_store
```

### Step 3: Run Storage Health Check
```powershell
# Run from the data folder so the default build/... roots resolve there.
cd "$InstallDir\data"
& "$InstallDir\ew-storage.exe" stats
```

### Step 4: Verify User Data Preservation
```powershell
# Check critical user data files
Get-Item "$InstallDir\data\config.json"
Get-Item "$InstallDir\data\engine.txt"
Get-ChildItem "$InstallDir\data\save" -File
Get-ChildItem "$InstallDir\data\play" -File
```

## Post-Deployment Verification

### Functional Tests
1. **Launcher Starts**: GUI opens without errors
2. **Settings Load**: Config.json reads correctly
3. **Game Detection**: Detects game installation
4. **Build System**: Can initiate a build (dry-run)
5. **Storage Stats**: Shows initialized storage systems

### Performance Verification
```bash
# Clean build benchmark
time cargo build --release
# Target: < 60 seconds

# Incremental build benchmark
touch src/main.rs && time cargo build --release
# Target: < 20 seconds

# Test suite benchmark
time cargo test
# Target: < 30 seconds
```

### Storage Efficiency Verification
After several builds, verify the following targets (unverified; not measured):
- Hard-link deduplication: 5x reduction (40GB → 8GB for 20 builds)
- Pipeline cache deduplication: 4x reduction
- Lift reuse rate: > 70%

## Rollback Procedure

### Emergency Rollback (< 5 minutes)
```powershell
# 1. Stop EmblemWeave if running
Stop-Process -Name "EmblemWeave" -Force -ErrorAction SilentlyContinue

# 2. Restore previous binary
$latestBackup = Get-ChildItem "$InstallDir\backups\" -Directory | Sort-Object LastWriteTime -Descending | Select-Object -First 1
Copy-Item "$($latestBackup.FullName)\EmblemWeave.exe" "$InstallDir\EmblemWeave.exe" -Force

# 3. Verify rollback
Get-Item "$InstallDir\EmblemWeave.exe"
Start-Process "$InstallDir\EmblemWeave.exe"
```

### Full Rollback (with storage reset)
```powershell
# WARNING: This resets all storage systems
# 1. Emergency rollback (above)
# 2. Remove storage directories
Remove-Item "$InstallDir\data\build" -Recurse -Force -ErrorAction SilentlyContinue

# 3. Restart launcher (reinitializes storage)
Start-Process "$InstallDir\EmblemWeave.exe"
```

## Deployment Artifacts

### Files to Deploy
| File | Source | Destination | Size |
|------|--------|-------------|------|
| EmblemWeave.exe | target/release/ | `<install-folder>\` | 18.5 MB |
| ew-storage.exe | target/release/ | `<install-folder>\` | 1.4 MB |

### Directories Preserved (NOT deployed)
| Directory | Purpose |
|-----------|---------|
| data/ | User config, saves, logs, engine.txt |
| backups/ | Binary backups |
| docs/ | Documentation |
| engine/ | Runtime engine files |
| upscalers/ | DLSS, XeSS, FSR, NIS, MAKO DLLs |

## Verification Checklist

- [ ] Binaries deployed and verified (18.5 MB launcher, 1.4 MB storage CLI)
- [ ] Storage CLI runs: `& "$InstallDir\ew-storage.exe" stats`
- [ ] Backup created in backups/pre-deploy-<timestamp>/
- [ ] User data directory (data/) intact
- [ ] Launcher starts successfully
- [ ] Settings load from config.json
- [ ] Game detection works
- [ ] Storage systems initialize (build/ subdirectories created)
- [ ] No errors in launcher-run.log
- [ ] Performance benchmarks meet targets

## Troubleshooting

### Launcher Won't Start
1. Check `<install-folder>\launcher-run.log` for errors
2. Verify Visual C++ Redistributable installed
3. Try running from command prompt to see console output (use debug build)

### Storage Errors
1. Check disk space: `Get-PSDrive (Split-Path -Qualifier $InstallDir).TrimEnd(':') | Select Used,Free`
2. Verify write permissions on `<install-folder>\data\`
3. Run storage cleanup: `& "$InstallDir\ew-storage.exe" cleanup`

### Build Failures
1. Verify toolchain: `--fetch-tools` flag
2. Check toolchain.log in data/
3. Ensure 16+ GB free space for builds

## Support Contacts

- **Build Issues**: Check `data/logs/build-*.log`
- **Runtime Issues**: Check `data/logs/runtime-*.log`
- **Storage Issues**: Check `data/logs/storage-*.log`
- **Crash Reports**: `data/crash/` directory