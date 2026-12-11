// C++ calls that return a class by value (x8 on arm64, hidden first argument on x86_64) and
// strings that cross into libc++. Build: clang++ -arch arm64 -O2 -std=c++17 -fno-exceptions
#include <cstdio>
#include <filesystem>
#include <locale>
#include <sstream>
#include <string>
#include <system_error>

int main(int argc, char **argv) {
  std::locale l = std::locale::classic();
  printf("1 [%s]\n", l.name().c_str());
  std::error_code ec(2, std::generic_category());
  printf("2 [%s] %d\n", ec.message().c_str(), ec.value());
  std::filesystem::path p("/usr/share/../bin/zsh");
  printf("3 [%s] [%s] [%s]\n", p.filename().c_str(), p.parent_path().c_str(), p.lexically_normal().c_str());
  printf("4 [%s] [%s]\n", std::to_string(3.25 * argc).c_str(), std::to_string(-7L * argc).c_str());
  std::stringstream ss;
  ss << "x=" << 1.5 << ' ' << 99;
  double d;
  int i;
  std::string tag;
  ss.seekg(0);
  std::getline(ss, tag, '=');
  ss >> d >> i;
  printf("5 [%s] %g %d [%s]\n", tag.c_str(), d, i, ss.str().c_str());
  std::string big(100 * argc, 'q');
  big += std::to_string(argc);
  printf("6 %zu %c%c\n", big.size(), big[0], big.back());
  std::ostringstream os;
  os.imbue(std::locale::classic());
  os << std::hex << 255;
  printf("7 [%s]\n", os.str().c_str());
  return 0;
}
