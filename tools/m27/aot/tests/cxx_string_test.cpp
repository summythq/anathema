#include <string>
#include <sstream>
#include <cstdio>
#include <stdexcept>
int main(int argc, char **argv) {
  std::string s = "short";
  s.append(" plus a fairly long tail that forces a heap allocation", 30 + argc);
  printf("1 [%s] %zu\n", s.c_str(), s.size());
  std::string t = "ab"; t.push_back('c'); t.resize(5, 'z');
  printf("2 [%s] %zu\n", t.c_str(), t.size());
  std::string u; u.assign("assigned via out-of-line call"); u.insert(0, "<<", 2); u.erase(2, 9);
  printf("3 [%s] %zu %zu\n", u.c_str(), u.size(), u.find('o'));
  std::ostringstream os; os << "n=" << 42 << " s=" << s.substr(0, 5) << " b=" << true;
  std::string r = os.str();
  printf("4 [%s]\n", r.c_str());
  std::string ts = std::to_string(12345 * argc);
  printf("5 [%s] %d\n", ts.c_str(), std::stoi(std::string("777")) + 0);
  std::string cat = "pre-" + t;
  printf("6 [%s]\n", cat.c_str());
  std::istringstream is("alpha beta\ngamma"); std::string w1, line; is >> w1; std::getline(is, line);
  printf("7 [%s][%s]\n", w1.c_str(), line.c_str());
  return 0;
}
