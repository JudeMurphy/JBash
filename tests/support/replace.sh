x=/a/b; p='/a'; h='#/'; t='%b'; g='//'
echo "1 ${x/$p/_}|${x/$g/_}|${x/$h/_}|${x/$t/_}|${x/"$h"/_}|${x//$h/_}|${x//$t/_}|${x/#$h/_}"
s='a b'; r1='\&'; r2='\\&'; r3='\\\\'; r4='\x'; r5='\'; r6='&\'
echo "2 ${s/ /$r1}|${s/ /$r2}|${s/ /$r3}|${s/ /$r4}|${s/ /$r5}|${s/ /$r6}|${s/ /"$r1"}|${s/ /"$r3"}"
echo "3 ${s/ /\&}|${s/ /\\&}|${s/ /\\\&}|${s/ /\x}|${s/ /\\}|${s/ /'&'}|${s/ /"&"}|${s/ /'\&'}|${s/ /"\&"}|${s/ /"\\&"}"
echo 4 ${s/ /\&} ${s/ /\\&} ${s/ /\\\&} ${s/ /\x} ${s/ /\\} ${s/ /'&'} ${s/ /"&"} ${s/ /'\&'} ${s/ /"\&"} ${s/ /"\\&"} ${s/ /&} ${s/ /$r1} ${s/ /$r2} ${s/ /$r3} ${s/ /$r4} ${s/ /$r6}
y=${s/ /&&}; z=${s/ /\&}; w="${s/ /$'&'}"; v=${s/ /$'\&'}; echo "5 $y|$z|$w|$v"
echo "6 ${s/ /$(echo '&')}|${s/ /"$(echo '&')"}|${s/ /`echo '\&'`}|${s/ /$((1+1))&}"
e=; echo "7 ${e/#/&x}|${s/#/[&]}|${s/%/[&]}|${s//?/&&}|${s/*/<&>}"
cat <<E1
8 ${s/ /&}|${s/ /\&}|${s/ /"&"}|${s/ /'&'}|${s/ /$r1}
E1
set -- '&' 'a b'; echo "9 ${2/ /$1}|${2/ /"$1"}|${2/ /$@}|${*/ /&}"
unset s x a t p
# ${x////_} and empty patterns. Expected output beside it, from Bash 5.3.
x=/a/b; f=dir/sub/file.txt; a=(p/q r/s); e=; set -- u/v w
echo "${x////:}|${f////-}|${f////}|${x///}|${x//\//:}|${f/\//}"
echo ${f////_}.log "${a[@]////_}" "${*////_}"
echo "${x//$e/Z}|${x/$e/Z}|${x//"$e"/Z}|${x/#$e/Z}|${x/#/Z}"
echo "${x///:}|${x//}|${x/}|${x////\\/}"
unset e a
# & in the replacement: patsub_replacement is on in Bash 5.3. Expected output beside it.
s='a b'; t='NAME x'; q='R&D'; r='<&>'; x=/a/b
echo "${s// /&}|${s// /\&}|${s// /$r}|${s// /"$r"}|${s/a/"&"}|${t/NAME/$q}|${t//NAME/'a&&b'}|${t/NAME/a && b}|${x/%b/[&]}|${x/#\/a/[&]}"
shopt -u patsub_replacement; echo "${s// /&}|${t/NAME/$q}"
shopt -s patsub_replacement
shopt -s extglob; f=a//b/c; y='#a#'; e=; k='*'; h='#'
echo "1 ${y/""#/P}|${y/''$h/P}|${y/$e#/P}|${y/$e$h/P}|${y/"$e"$h/P}"
echo "2 ${f//*(/)}|${f//+(/)/-}|${f//@(a|b)/_}|${f//b*(/)}|${f//?(/)c/X}|${f//[!/]/_}"
i=0; echo "3 ${u/a/$((i++))}|${u-n}|$i|${u/#/x}|${a[@]/#/x}"; set --; echo "4 ${@/#/x}|${*/#/x}|${1/#/x}"
# In loops, which are run as a whole.
(set -u; for i in {1..9}; do x=${i//1/2}; [ $i = 6 ] && x=${u//a/b}; done 2>/dev/null; echo no); echo "1 $?"
v=aAbB; for i in {1..9}; do x=${v//a/_}; [ $i = 6 ] && shopt -s nocasematch; done; echo "2 $x ${v//b/_}"; shopt -u nocasematch
n=; for i in {01..10..4} {5..-1..3} {a..g..2} {7..7} {2..1..0}; do n=$n[$i]; done; echo "3 $n"
unset n v x i
