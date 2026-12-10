;; gy under headless segel, loaded by scripts/clipboard-check through `segel --headless-eval`:
;; a virtual keyboard types j g y into oilfm, oilfm quits, then wl-paste reads the clipboard.
;; Writes GY_OUT/facts.edn.
(ns clipboard-check
  (:require [babashka.fs :as fs]
            [babashka.process :as p]
            [segel.core :as core]
            [segel.default :as defaults]
            [segel.main :as vm]))
(def out-dir (System/getenv "GY_OUT"))
(def bin (System/getenv "OILFM_BIN"))
(alter-var-root #'defaults/spawn! (constantly (fn [& _] nil)))
(defn pump! [ms]
  (let [deadline (+ (System/currentTimeMillis) ms)]
    (loop []
      (doseq [ev (core/step! 2)] (vm/handle-event! ev))
      (when (< (System/currentTimeMillis) deadline) (recur)))))
(defn key! [code] (core/inject-key! 0 code true) (pump! 40) (core/inject-key! 0 code false) (pump! 120))
(def dir (str out-dir "/tree"))
(fs/create-dirs (str dir "/sub"))
(spit (str dir "/alpha.txt") "a")
(def env {"WAYLAND_DISPLAY" (core/socket-name)})
(def kb (p/process [(System/getenv "VKBD")] {:extra-env env :err :inherit}))
(def kb-ready (future (.readLine (java.io.BufferedReader. (java.io.InputStreamReader. (:out kb))))))
(let [d (+ (System/currentTimeMillis) 5000)]
  (loop [] (doseq [ev (core/step! 2)] (vm/handle-event! ev))
    (when (and (not (realized? kb-ready)) (< (System/currentTimeMillis) d)) (recur))))
(def fm (p/process [bin dir] {:out (str out-dir "/oilfm.out") :err (str out-dir "/oilfm.err") :extra-env env}))
(pump! 4000)
(core/inject-pointer! 400.0 300.0)
(pump! 200)
(core/inject-button! 272 true) (pump! 60) (core/inject-button! 272 false) (pump! 300)
(key! 36) ;; j
(key! 34) ;; g
(key! 21) ;; y
(pump! 500)
;; Quit oilfm first: the path must outlive it.
(p/destroy fm)
(deref fm 3000 nil)
(pump! 500)
(defn paste []
  (let [pr (p/process ["wl-paste" "--no-newline"] {:out :string :err :string :extra-env env})]
    (let [deadline (+ (System/currentTimeMillis) 4000)]
      (while (and (p/alive? pr) (< (System/currentTimeMillis) deadline)) (pump! 50)))
    (when (p/alive? pr) (p/destroy pr))
    (let [r (deref pr 1000 nil)] {:exit (:exit r) :out (:out r) :err (:err r)})))
(def pasted (paste))
(p/destroy kb)
(pump! 200)
(spit (str out-dir "/facts.edn") (pr-str {:pasted pasted :keyboard (deref kb-ready 10 :timeout) :want (str dir "/alpha.txt")}))
