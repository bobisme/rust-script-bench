(define tenant __TENANT__)
(define revision __REVISION__)

(define (run n items)
  (let ((excess (max 0 (- (cadr items) 8 (modulo tenant 13)))))
    (+ 17 (* tenant 3) (* (car items) (+ 4 (modulo tenant 5)))
       (* (car (cddr items)) 5) (* excess (+ 3 revision)) revision)))
