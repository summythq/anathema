#!/usr/bin/env python3
"""Writes Anathema.xcodeproj (project.pbxproj and the two shared schemes) for the companion app.

Run it again after adding or removing a source file: python3 generate-xcodeproj.py
No third party tools. The ids are made from names, so the output is the same every time.
"""
import hashlib, os, sys

HERE = os.path.dirname(os.path.abspath(__file__))
PROJ = os.path.join(HERE, "Anathema.xcodeproj")

# The app's version is the system's: each release sets it in one place (anathema-rootapply's SYSTEM_VERSION). Run this
# again after that. A test in anathema-flash fails until then.
with open(os.path.join(HERE, "../../crates/anathema-rootapply/src/lib.rs")) as f:
    VERSION = f.read().split('SYSTEM_VERSION: &str = "')[1].split('"')[0]


def oid(name):
    return hashlib.md5(name.encode()).hexdigest()[:24].upper()


def swift_files(sub):
    out = []
    for root, _, files in os.walk(os.path.join(HERE, sub)):
        for f in sorted(files):
            if f.endswith(".swift"):
                out.append(os.path.relpath(os.path.join(root, f), os.path.join(HERE, sub)))
    return sorted(out)


def q(s):
    return '"' + s.replace('"', '\\"') + '"'


app_src = swift_files("Sources/AnathemaCompanion")
test_src = swift_files("Tests/AnathemaCompanionTests")

objs = []  # (id, comment, text)


def add(i, comment, body):
    objs.append((i, comment, body))


def settings(d):
    return "{\n" + "".join(f"\t\t\t\t{k} = {v};\n" for k, v in sorted(d.items())) + "\t\t\t}"


# files
ids = {}
for f in app_src:
    ids["a:" + f] = oid("fileref:app:" + f)
    ids["ab:" + f] = oid("build:app:" + f)
for f in test_src:
    ids["t:" + f] = oid("fileref:test:" + f)
    ids["tb:" + f] = oid("build:test:" + f)
info_ref = oid("fileref:Info.plist")
app_product, test_product = oid("product:app"), oid("product:tests")

for f in app_src:
    add(ids["a:" + f], f, f'{{isa = PBXFileReference; lastKnownFileType = sourcecode.swift; name = {q(os.path.basename(f))}; path = {q(f)}; sourceTree = "<group>"; }}')
    add(ids["ab:" + f], f + " in Sources", f'{{isa = PBXBuildFile; fileRef = {ids["a:" + f]}; }}')
for f in test_src:
    add(ids["t:" + f], f, f'{{isa = PBXFileReference; lastKnownFileType = sourcecode.swift; name = {q(os.path.basename(f))}; path = {q(f)}; sourceTree = "<group>"; }}')
    add(ids["tb:" + f], f + " in Sources", f'{{isa = PBXBuildFile; fileRef = {ids["t:" + f]}; }}')
# files copied into the app's Resources
res_src = sorted(os.listdir(os.path.join(HERE, "Sources/AnathemaCompanion/Resources")))
res_builds = []
for f in res_src:
    ref, build = oid("fileref:res:" + f), oid("build:res:" + f)
    ids["r:" + f] = ref
    res_builds.append(build)
    add(ref, f, f'{{isa = PBXFileReference; lastKnownFileType = text.json; name = {q(f)}; path = {q("Resources/" + f)}; sourceTree = "<group>"; }}')
    add(build, f + " in Resources", f'{{isa = PBXBuildFile; fileRef = {ref}; }}')
add(info_ref, "Info.plist", '{isa = PBXFileReference; lastKnownFileType = text.plist.xml; path = Info.plist; sourceTree = "<group>"; }')
add(app_product, "Anathema.app", '{isa = PBXFileReference; explicitFileType = wrapper.application; includeInIndex = 0; path = Anathema.app; sourceTree = BUILT_PRODUCTS_DIR; }')
add(test_product, "AnathemaTests.xctest", '{isa = PBXFileReference; explicitFileType = wrapper.cfbundle; includeInIndex = 0; path = AnathemaTests.xctest; sourceTree = BUILT_PRODUCTS_DIR; }')

# groups: Screens is a subgroup of the app sources
def group_children(files, prefix):
    top = [f for f in files if "/" not in f]
    subs = sorted({f.split("/")[0] for f in files if "/" in f})
    return top, subs

top, subs = group_children(app_src, "a:")
sub_groups = {}
for s in subs:
    gid = oid("group:app:" + s)
    kids = [f for f in app_src if f.startswith(s + "/")]
    add(gid, s, f'{{isa = PBXGroup; children = (\n' + "".join(f'\t\t\t\t{ids["a:" + k]} /* {k} */,\n' for k in kids) + f'\t\t\t); name = {q(s)}; path = {q(s)}; sourceTree = "<group>"; }}')
    sub_groups[s] = (gid, kids)
# files in subgroups are referenced relative to the subgroup path, so rewrite their path
for i, (oi, c, b) in enumerate(objs):
    for s, (gid, kids) in sub_groups.items():
        for k in kids:
            if oi == ids["a:" + k]:
                n = os.path.basename(k)
                objs[i] = (oi, c, f'{{isa = PBXFileReference; lastKnownFileType = sourcecode.swift; path = {q(n)}; sourceTree = "<group>"; }}')

app_group, test_group, products, main_group = oid("group:app"), oid("group:tests"), oid("group:products"), oid("group:main")
add(app_group, "Sources", '{isa = PBXGroup; children = (\n' + "".join(f'\t\t\t\t{ids["a:" + f]} /* {f} */,\n' for f in top)
    + "".join(f'\t\t\t\t{g} /* {s} */,\n' for s, (g, _) in sub_groups.items())
    + "".join(f'\t\t\t\t{ids["r:" + f]} /* {f} */,\n' for f in res_src)
    + '\t\t\t); path = Sources/AnathemaCompanion; sourceTree = "<group>"; }')
add(test_group, "Tests", '{isa = PBXGroup; children = (\n' + "".join(f'\t\t\t\t{ids["t:" + f]} /* {f} */,\n' for f in test_src)
    + '\t\t\t); path = Tests/AnathemaCompanionTests; sourceTree = "<group>"; }')
add(products, "Products", f'{{isa = PBXGroup; children = (\n\t\t\t\t{app_product} /* Anathema.app */,\n\t\t\t\t{test_product} /* AnathemaTests.xctest */,\n\t\t\t); name = Products; sourceTree = "<group>"; }}')
add(main_group, "", f'{{isa = PBXGroup; children = (\n\t\t\t\t{info_ref} /* Info.plist */,\n\t\t\t\t{app_group} /* Sources */,\n\t\t\t\t{test_group} /* Tests */,\n\t\t\t\t{products} /* Products */,\n\t\t\t); sourceTree = "<group>"; }}')

# packages: the installer package, by path
pkg_ref = oid("pkg:macos")
add(pkg_ref, 'XCLocalSwiftPackageReference "../../installers/macos"', '{isa = XCLocalSwiftPackageReference; relativePath = "../../installers/macos"; }')
deps = {}
for target in ("app", "test"):
    for prod in ("AnathemaKit", "AnathemaUI"):
        did, bid = oid(f"dep:{target}:{prod}"), oid(f"depbuild:{target}:{prod}")
        add(did, prod, f'{{isa = XCSwiftPackageProductDependency; package = {pkg_ref}; productName = {prod}; }}')
        add(bid, f"{prod} in Frameworks", f'{{isa = PBXBuildFile; productRef = {did}; }}')
        deps[(target, prod)] = (did, bid)

# build phases
def phase_obj(isa, key, files):
    i = oid(f"phase:{isa}:{key}")
    add(i, isa.replace("PBX", "").replace("BuildPhase", ""), f'{{isa = {isa}; buildActionMask = 2147483647; files = (\n' + "".join(f'\t\t\t\t{f},\n' for f in files) + '\t\t\t); runOnlyForDeploymentPostprocessing = 0; }')
    return i

app_sources = phase_obj("PBXSourcesBuildPhase", "app", [ids["ab:" + f] for f in app_src])
app_frames = phase_obj("PBXFrameworksBuildPhase", "app", [deps[("app", p)][1] for p in ("AnathemaKit", "AnathemaUI")])
app_res = phase_obj("PBXResourcesBuildPhase", "app", res_builds)
test_sources = phase_obj("PBXSourcesBuildPhase", "test", [ids["tb:" + f] for f in test_src])
test_frames = phase_obj("PBXFrameworksBuildPhase", "test", [deps[("test", p)][1] for p in ("AnathemaKit", "AnathemaUI")])
test_res = phase_obj("PBXResourcesBuildPhase", "test", [])

# settings
common = {
    "SDKROOT": "macosx", "SUPPORTED_PLATFORMS": q("macosx"),
    "MACOSX_DEPLOYMENT_TARGET": "27.0", "ARCHS": "arm64", "ONLY_ACTIVE_ARCH": "NO",
    "SWIFT_VERSION": "6.0", "SWIFT_STRICT_CONCURRENCY": "complete",
    "CODE_SIGN_IDENTITY": q("-"), "CODE_SIGN_STYLE": "Manual", "ENABLE_HARDENED_RUNTIME": "NO",
    "MARKETING_VERSION": VERSION, "CURRENT_PROJECT_VERSION": VERSION,
    "CLANG_ENABLE_MODULES": "YES", "ENABLE_USER_SCRIPT_SANDBOXING": "NO",
}
proj_debug = dict(common, SWIFT_OPTIMIZATION_LEVEL=q("-Onone"), DEBUG_INFORMATION_FORMAT="dwarf",
                  SWIFT_ACTIVE_COMPILATION_CONDITIONS=q("DEBUG"), ENABLE_TESTABILITY="YES")
proj_release = dict(common, SWIFT_OPTIMIZATION_LEVEL=q("-O"), SWIFT_COMPILATION_MODE="wholemodule",
                    DEBUG_INFORMATION_FORMAT="dwarf-with-dsym", ENABLE_TESTABILITY="NO")
app_set = {
    "PRODUCT_NAME": "Anathema", "PRODUCT_BUNDLE_IDENTIFIER": "net.summyt.anathema", "PRODUCT_MODULE_NAME": "AnathemaCompanion",
    "INFOPLIST_FILE": "Info.plist", "GENERATE_INFOPLIST_FILE": "NO", "ENABLE_APP_SANDBOX": "NO",
    "COMBINE_HIDPI_IMAGES": "YES", "LD_RUNPATH_SEARCH_PATHS": q("$(inherited) @executable_path/../Frameworks"),
}
test_set = {
    "PRODUCT_NAME": "AnathemaTests", "PRODUCT_BUNDLE_IDENTIFIER": "net.summyt.anathema.tests", "GENERATE_INFOPLIST_FILE": "YES",
    "TEST_HOST": q("$(BUILT_PRODUCTS_DIR)/Anathema.app/Contents/MacOS/Anathema"), "BUNDLE_LOADER": q("$(TEST_HOST)"),
    "LD_RUNPATH_SEARCH_PATHS": q("$(inherited) @loader_path/../Frameworks @executable_path/../Frameworks"),
}
cfgs = {}
def configs(key, debug, release):
    ids_ = []
    for name, s in (("Debug", debug), ("Release", release)):
        i = oid(f"cfg:{key}:{name}")
        add(i, name, f'{{isa = XCBuildConfiguration; buildSettings = {settings(s)}; name = {name}; }}')
        ids_.append((i, name))
    li = oid(f"cfglist:{key}")
    add(li, key, f'{{isa = XCConfigurationList; buildConfigurations = (\n' + "".join(f'\t\t\t\t{i} /* {n} */,\n' for i, n in ids_)
        + '\t\t\t); defaultConfigurationIsVisible = 0; defaultConfigurationName = Release; }')
    return li
proj_cfg = configs("project", proj_debug, proj_release)
app_cfg = configs("app", app_set, app_set)
test_cfg = configs("test", test_set, test_set)

app_target, test_target = oid("target:app"), oid("target:test")
proxy, dep = oid("proxy"), oid("targetdep")
add(proxy, "PBXContainerItemProxy", f'{{isa = PBXContainerItemProxy; containerPortal = {oid("project")}; proxyType = 1; remoteGlobalIDString = {app_target}; remoteInfo = Anathema; }}')
add(dep, "PBXTargetDependency", f'{{isa = PBXTargetDependency; target = {app_target}; targetProxy = {proxy}; }}')
add(app_target, "Anathema", f'{{isa = PBXNativeTarget; buildConfigurationList = {app_cfg}; buildPhases = (\n\t\t\t\t{app_sources},\n\t\t\t\t{app_frames},\n\t\t\t\t{app_res},\n\t\t\t); buildRules = (\n\t\t\t); dependencies = (\n\t\t\t); name = Anathema; packageProductDependencies = (\n'
    + "".join(f'\t\t\t\t{deps[("app", p)][0]} /* {p} */,\n' for p in ("AnathemaKit", "AnathemaUI"))
    + f'\t\t\t); productName = Anathema; productReference = {app_product}; productType = "com.apple.product-type.application"; }}')
add(test_target, "AnathemaTests", f'{{isa = PBXNativeTarget; buildConfigurationList = {test_cfg}; buildPhases = (\n\t\t\t\t{test_sources},\n\t\t\t\t{test_frames},\n\t\t\t\t{test_res},\n\t\t\t); buildRules = (\n\t\t\t); dependencies = (\n\t\t\t\t{dep} /* PBXTargetDependency */,\n\t\t\t); name = AnathemaTests; packageProductDependencies = (\n'
    + "".join(f'\t\t\t\t{deps[("test", p)][0]} /* {p} */,\n' for p in ("AnathemaKit", "AnathemaUI"))
    + f'\t\t\t); productName = AnathemaTests; productReference = {test_product}; productType = "com.apple.product-type.bundle.unit-test"; }}')
add(oid("project"), "Project object", f'{{isa = PBXProject; attributes = {{BuildIndependentTargetsInParallel = 1; LastSwiftUpdateCheck = 2700; LastUpgradeCheck = 2700; }}; buildConfigurationList = {proj_cfg}; compatibilityVersion = "Xcode 14.0"; developmentRegion = en; hasScannedForEncodings = 0; knownRegions = (\n\t\t\ten,\n\t\t\tBase,\n\t\t); mainGroup = {main_group}; packageReferences = (\n\t\t\t\t{pkg_ref} /* XCLocalSwiftPackageReference "../../installers/macos" */,\n\t\t); productRefGroup = {products}; projectDirPath = ""; projectRoot = ""; targets = (\n\t\t\t\t{app_target} /* Anathema */,\n\t\t\t\t{test_target} /* AnathemaTests */,\n\t\t); }}')

# write the pbxproj, grouped by isa
order = ["PBXBuildFile", "PBXContainerItemProxy", "PBXFileReference", "PBXFrameworksBuildPhase", "PBXGroup", "PBXNativeTarget", "PBXProject",
         "PBXResourcesBuildPhase", "PBXSourcesBuildPhase", "PBXTargetDependency", "XCBuildConfiguration", "XCConfigurationList",
         "XCLocalSwiftPackageReference", "XCSwiftPackageProductDependency"]
def isa_of(body):
    return body.split("isa = ")[1].split(";")[0]
out = ["// !$*UTF8*$!\n{\n\tarchiveVersion = 1;\n\tclasses = {\n\t};\n\tobjectVersion = 77;\n\tobjects = {\n"]
for isa in order:
    mine = sorted([o for o in objs if isa_of(o[2]) == isa], key=lambda o: o[0])
    if not mine: continue
    out.append(f"\n/* Begin {isa} section */\n")
    for i, c, b in mine:
        out.append(f"\t\t{i}" + (f" /* {c} */" if c else "") + f" = {b};\n")
    out.append(f"/* End {isa} section */\n")
out.append(f"\t}};\n\trootObject = {oid('project')} /* Project object */;\n}}\n")
os.makedirs(PROJ, exist_ok=True)
open(os.path.join(PROJ, "project.pbxproj"), "w").write("".join(out))

# shared schemes: the app, with the tests in its test action
def scheme(name):
    return f'''<?xml version="1.0" encoding="UTF-8"?>
<Scheme LastUpgradeVersion = "2700" version = "1.7">
   <BuildAction parallelizeBuildables = "YES" buildImplicitDependencies = "YES">
      <BuildActionEntries>
         <BuildActionEntry buildForTesting = "YES" buildForRunning = "YES" buildForProfiling = "YES" buildForArchiving = "YES" buildForAnalyzing = "YES">
            <BuildableReference BuildableIdentifier = "primary" BlueprintIdentifier = "{app_target}" BuildableName = "Anathema.app" BlueprintName = "Anathema" ReferencedContainer = "container:Anathema.xcodeproj">
            </BuildableReference>
         </BuildActionEntry>
      </BuildActionEntries>
   </BuildAction>
   <TestAction buildConfiguration = "Debug" selectedDebuggerIdentifier = "Xcode.DebuggerFoundation.Debugger.LLDB" selectedLauncherIdentifier = "Xcode.DebuggerFoundation.Launcher.LLDB" shouldUseLaunchSchemeArgsEnv = "YES">
      <Testables>
         <TestableReference skipped = "NO">
            <BuildableReference BuildableIdentifier = "primary" BlueprintIdentifier = "{test_target}" BuildableName = "AnathemaTests.xctest" BlueprintName = "AnathemaTests" ReferencedContainer = "container:Anathema.xcodeproj">
            </BuildableReference>
         </TestableReference>
      </Testables>
   </TestAction>
   <LaunchAction buildConfiguration = "Debug" selectedDebuggerIdentifier = "Xcode.DebuggerFoundation.Debugger.LLDB" selectedLauncherIdentifier = "Xcode.DebuggerFoundation.Launcher.LLDB" launchStyle = "0" useCustomWorkingDirectory = "NO" ignoresPersistentStateOnLaunch = "NO" debugDocumentVersioning = "YES" debugServiceExtension = "internal" allowLocationSimulation = "YES">
      <BuildableProductRunnable runnableDebuggingMode = "0">
         <BuildableReference BuildableIdentifier = "primary" BlueprintIdentifier = "{app_target}" BuildableName = "Anathema.app" BlueprintName = "Anathema" ReferencedContainer = "container:Anathema.xcodeproj">
         </BuildableReference>
      </BuildableProductRunnable>
   </LaunchAction>
   <ProfileAction buildConfiguration = "Release" shouldUseLaunchSchemeArgsEnv = "YES" savedToolIdentifier = "" useCustomWorkingDirectory = "NO" debugDocumentVersioning = "YES">
   </ProfileAction>
   <AnalyzeAction buildConfiguration = "Debug">
   </AnalyzeAction>
   <ArchiveAction buildConfiguration = "Release" revealArchiveInOrganizer = "YES">
   </ArchiveAction>
</Scheme>
'''
sd = os.path.join(PROJ, "xcshareddata", "xcschemes")
os.makedirs(sd, exist_ok=True)
for n in ("Anathema", "AnathemaCompanion"):
    open(os.path.join(sd, n + ".xcscheme"), "w").write(scheme(n))
print("wrote", PROJ)
