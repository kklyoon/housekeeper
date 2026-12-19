/// macOS 번들/패키지 디렉토리 확장자 목록 (단일 원자적 리프로 취급)
pub const BUNDLE_EXTENSIONS: &[&str] = &[
    ".app",
    ".xcarchive",
    ".xcodeproj",
    ".xcworkspace",
    ".framework",
    ".photoslibrary",
    ".appex",
    ".bundle",
    ".kext",
    ".plugin",
    ".pkg",
    ".playground",
    ".rtfd",
];

/// Smart Unit 모드에서 이름만으로 가상 리프로 간주하는 디렉토리
pub const SMART_UNIT_NAMES: &[&str] = &[
    "node_modules",
    ".venv",
    "venv",
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
    ".next",
    ".nuxt",
    ".turbo",
    "_cacache",
    ".parcel-cache",
    ".gradle-cache",
];

/// 항상 스캔에서 제외할 가상/시스템 루트 절대 경로
pub const SYSTEM_EXCLUDED_PATHS: &[&str] = &[
    "/dev",
    "/System/Volumes/Data",
    "/System/Volumes/VM",
    "/System/Volumes/Preboot",
    "/System/Volumes/Update",
    "/System/Volumes/Recovery",
    "/.Spotlight-V100",
    "/.fseventsd",
    "/.Trashes",
];

/// 어떤 플래그로도 절대 삭제할 수 없는 최상위 금지 경로
pub const ABSOLUTE_FORBIDDEN_PATHS: &[&str] = &[
    "/",
    "/System",
    "/usr",
    "/bin",
    "/sbin",
    "/etc",
    "/var",
    "/private",
    "/dev",
    "/Library",
    "/Applications",
];

/// Protected 등급 홈 상대 경로 접두사
pub const PROTECTED_HOME_PREFIXES: &[(&str, &str)] = &[
    ("Documents", "사용자 문서 폴더"),
    ("Desktop", "데스크탑 폴더"),
    ("Pictures", "사진 라이브러리 영역"),
    ("Music", "음악 폴더"),
    ("Movies", "동영상 폴더"),
    (".ssh", "SSH 인증 키 디렉토리"),
    (".gnupg", "GPG 키 디렉토리"),
    (".config", "환경 설정 디렉토리"),
    (".aws", "AWS 자격 증명 디렉토리"),
    (".kube", "Kubernetes 설정 디렉토리"),
    ("Library/Keychains", "macOS 키체인"),
    ("Library/Application Support", "앱 데이터 영역"),
    ("Library/Mail", "메일 데이터"),
    ("Library/Messages", "메시지 데이터"),
];

/// Safe 등급 홈 상대 경로 접두사 (하위 항목이 재생성 가능한 캐시/산출물)
pub const SAFE_HOME_PREFIXES: &[(&str, &str)] = &[
    ("Library/Caches", "macOS 앱 캐시"),
    ("Library/Developer/Xcode/DerivedData", "Xcode DerivedData"),
    ("Library/Developer/Xcode/Archives", "Xcode Archives"),
    ("Library/Developer/Xcode/iOS DeviceSupport", "Xcode DeviceSupport"),
    ("Library/Developer/CoreSimulator/Caches", "CoreSimulator 캐시"),
    ("Library/Logs", "사용자 앱 로그"),
    (".gradle/caches", "Gradle 캐시"),
    (".gradle/wrapper/dists", "Gradle Wrapper 배포본"),
    (".npm/_cacache", "npm 캐시"),
    (".pnpm-store", "pnpm 스토어"),
    (".cargo/registry/cache", "Cargo 레지스트리 캐시"),
    (".pub-cache", "Dart/Flutter pub 캐시"),
    (".cache", "공용 사용자 캐시"),
    (".Trash", "휴지통"),
];

/// Caution 등급 홈 상대 경로 접두사 (재다운로드 비용 또는 확인 필요)
pub const CAUTION_HOME_PREFIXES: &[(&str, &str)] = &[
    ("Library/Android/sdk", "Android SDK (구버전 확인 필요)"),
    (".android/avd", "Android 에뮬레이터 이미지"),
    ("Library/Developer/CoreSimulator/Devices", "시뮬레이터 디바이스"),
    ("Downloads", "다운로드 폴더"),
    ("Library/Containers", "앱 컨테이너 데이터"),
];

/// Safe 등급으로 분류할 디렉토리 이름 (프로젝트 위치 무관)
pub const SAFE_DIR_NAMES: &[(&str, &str)] = &[
    ("node_modules", "npm/yarn/pnpm 의존성"),
    ("__pycache__", "Python 바이트코드 캐시"),
    (".pytest_cache", "pytest 캐시"),
    (".mypy_cache", "mypy 캐시"),
    (".next", "Next.js 빌드 캐시"),
    (".nuxt", "Nuxt 빌드 캐시"),
    (".turbo", "Turborepo 캐시"),
    ("_cacache", "npm 콘텐츠 캐시"),
    (".parcel-cache", "Parcel 빌드 캐시"),
];

/// Protected 등급으로 분류할 디렉토리 이름 (프로젝트 위치 무관)
pub const PROTECTED_DIR_NAMES: &[(&str, &str)] = &[
    (".git", "Git 저장소 메타데이터"),
    (".ssh", "SSH 인증 키"),
    (".gnupg", "GPG 키"),
];
