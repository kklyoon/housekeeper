class Housekeeper < Formula
  # 저장소 설명 및 홈페이지
  desc "Ultra-fast macOS leaf directory disk scanner, TUI cleaner, and MCP server"
  homepage "https://github.com/kklyoon/housekeeper"
  version "0.1.1"
  license "MIT"

  # Apple Silicon(arm64) macOS 릴리즈 바이너리 전용 설정
  on_macos do
    on_arm do
      url "https://github.com/kklyoon/housekeeper/releases/download/v#{version}/housekeeper-v#{version}-aarch64-apple-darwin.tar.gz"
      sha256 "595776533fc2fa1f5ca50ed0b4ef132b537a136841c615b0625004893069129a"
    end
  end

  def install
    # 압축 해제된 디렉토리 내 실행 바이너리를 Homebrew bin 경로에 설치
    bin.install "housekeeper"
  end

  test do
    # 설치 후 버전 출력 정상 여부 검증
    assert_match version.to_s, shell_output("#{bin}/housekeeper --version")
  end
end
